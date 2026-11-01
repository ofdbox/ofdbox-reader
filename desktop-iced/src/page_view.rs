//! iced shader primitive that blits page tiles coming from folio's wgpu backend.
//!
//! The UI thread computes tile placements ([`plan`](crate::plan)) and passes them here;
//! each placement becomes one textured quad. Tiles are cached as GPU textures (zero-copy:
//! folio renders directly into a texture that we sample), with an LRU budget.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use iced::Rectangle;
use iced::mouse;
use iced::wgpu;
use iced::widget::shader::{self, Viewport};

use ofdbox_folio::ir::Page;
use ofdbox_folio::render::{WgpuBackend, WgpuContext, WgpuTarget};
use ofdbox_reader_view::raster::wgpu::scene_supported_with;
use ofdbox_reader_view::{CpuRasterizer, Rasterizer, TileKey, TilePlacement, TileView};

/// Cache budget for tile textures (RGBA bytes plus per-tile overhead).
const TILE_BUDGET_BYTES: usize = 96 * 1024 * 1024;

/// Which rasterizer to use for page tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    /// folio's wgpu backend on iced's device (falls back to CPU when unsupported).
    Gpu,
    /// vello_cpu, uploaded as textures.
    Cpu,
}

impl RenderMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Gpu => "GPU",
            Self::Cpu => "CPU",
        }
    }
}

/// One frame of the page view: where to draw tiles, and the parsed pages they belong to.
pub struct PageScene {
    pub placements: Vec<TilePlacement>,
    pub viewport_px: (u32, u32),
    pub pages: HashMap<u32, Arc<Page>>,
    /// Increments whenever a new document is opened (invalidates the tile cache).
    pub session: u64,
    pub render_mode: RenderMode,
}

impl<Message> shader::Program<Message> for PageScene {
    type State = ();
    type Primitive = PagePrimitive;

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        PagePrimitive {
            placements: self.placements.clone(),
            viewport_px: self.viewport_px,
            pages: self.pages.clone(),
            session: self.session,
            render_mode: self.render_mode,
        }
    }
}

#[derive(Debug)]
pub struct PagePrimitive {
    placements: Vec<TilePlacement>,
    viewport_px: (u32, u32),
    pages: HashMap<u32, Arc<Page>>,
    session: u64,
    render_mode: RenderMode,
}

impl shader::Primitive for PagePrimitive {
    type Pipeline = PagePipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _bounds: &Rectangle,
        _viewport: &Viewport,
    ) {
        pipeline.prepare_tiles(
            device,
            queue,
            &self.placements,
            self.viewport_px,
            &self.pages,
            self.session,
            self.render_mode,
        );
    }

    fn render(
        &self,
        pipeline: &Self::Pipeline,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        clip_bounds: &Rectangle<u32>,
    ) {
        pipeline.draw(encoder, target, clip_bounds);
    }
}

struct TileEntry {
    bind_group: wgpu::BindGroup,
    /// NDC rect of the tile: (left, top, right, bottom).
    uniform: wgpu::Buffer,
    bytes: usize,
    last_used: u64,
    _keepalive: TileKeepalive,
}

#[allow(dead_code)]
enum TileKeepalive {
    Gpu(WgpuTarget),
    Cpu(wgpu::Texture),
}

pub struct PagePipeline {
    blit: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    context: Option<Arc<WgpuContext>>,
    backend: Option<WgpuBackend>,
    tiles: HashMap<TileKey, TileEntry>,
    bytes: usize,
    frame: u64,
    draw_list: Vec<TileKey>,
    identity: Option<(u64, u8)>,
}

impl shader::Pipeline for PagePipeline {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("page.blit.shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(include_str!(
                "page.wgsl"
            ))),
        });

        let bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("page.blit.bind_group_layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("page.blit.sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("page.blit.pipeline_layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let fragment_entry = if format.is_srgb() {
            "fs_srgb"
        } else {
            "fs_unorm"
        };

        let blit = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("page.blit.pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(fragment_entry),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview: None,
            cache: None,
        });

        let _ = queue;

        Self {
            blit,
            bind_group_layout,
            sampler,
            context: None,
            backend: None,
            tiles: HashMap::new(),
            bytes: 0,
            frame: 0,
            draw_list: Vec::new(),
            identity: None,
        }
    }
}

impl PagePipeline {
    fn ensure_backend(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        if self.context.is_none() {
            let context = Arc::new(WgpuContext::from_device_queue(
                device.clone(),
                queue.clone(),
            ));
            self.backend = WgpuBackend::from_shared(Arc::clone(&context)).ok();
            self.context = Some(context);
        }
        self.backend.is_some()
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_tiles(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        placements: &[TilePlacement],
        viewport_px: (u32, u32),
        pages: &HashMap<u32, Arc<Page>>,
        session: u64,
        render_mode: RenderMode,
    ) {
        let mode_byte = match render_mode {
            RenderMode::Gpu => 0,
            RenderMode::Cpu => 1,
        };
        let identity = (session, mode_byte);
        if self.identity != Some(identity) {
            self.tiles.clear();
            self.bytes = 0;
            self.identity = Some(identity);
        }
        if !self.ensure_backend(device, queue) {
            self.draw_list.clear();
            return;
        }

        self.frame += 1;
        let started = Instant::now();
        let mut draw_list = Vec::with_capacity(placements.len());
        let mut rendered = 0usize;
        let viewport_width = viewport_px.0.max(1) as f32;
        let viewport_height = viewport_px.1.max(1) as f32;

        for placement in placements {
            let key = placement.key;
            if !self.tiles.contains_key(&key) {
                let Some(page) = pages.get(&key.page) else {
                    continue;
                };
                let size = (placement.width, placement.height);
                let dpi = f64::from(key.dpi);
                let origin = (
                    (key.col * ofdbox_reader_view::TILE_PX) as f64,
                    (key.row * ofdbox_reader_view::TILE_PX) as f64,
                );
                let ok = match render_mode {
                    RenderMode::Cpu => {
                        self.render_tile_cpu(device, queue, page, key, size, dpi, origin)
                    }
                    RenderMode::Gpu => {
                        self.render_tile_gpu(device, queue, page, key, size, dpi, origin)
                            || self.render_tile_cpu(device, queue, page, key, size, dpi, origin)
                    }
                };
                if !ok {
                    continue;
                }
                rendered += 1;
            }

            let left = 2.0 * placement.x as f32 / viewport_width - 1.0;
            let right = 2.0 * (placement.x + placement.width as i32) as f32 / viewport_width - 1.0;
            let top = 1.0 - 2.0 * placement.y as f32 / viewport_height;
            let bottom =
                1.0 - 2.0 * (placement.y + placement.height as i32) as f32 / viewport_height;

            if let Some(entry) = self.tiles.get_mut(&key) {
                entry.last_used = self.frame;
                queue.write_buffer(
                    &entry.uniform,
                    0,
                    bytemuck::cast_slice(&[left, top, right, bottom]),
                );
            }
            draw_list.push(key);
        }

        self.draw_list = draw_list;
        self.evict();

        if rendered > 0 {
            eprintln!(
                "tiles: rendered {rendered}, visible {}, cached {} ({:.1} MB), {:.0} ms",
                self.draw_list.len(),
                self.tiles.len(),
                self.bytes as f64 / (1024.0 * 1024.0),
                started.elapsed().as_millis()
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tile_gpu(
        &mut self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        page: &Arc<Page>,
        key: TileKey,
        size: (u32, u32),
        dpi: f64,
        origin: (f64, f64),
    ) -> bool {
        let Some(context) = self.context.as_ref() else {
            return false;
        };
        let Some(backend) = self.backend.as_ref() else {
            return false;
        };
        if !scene_supported_with(&page.content, &backend.capabilities()) {
            return false;
        }
        let Ok(target) = WgpuTarget::from_pixels(context, size.0, size.1, dpi) else {
            return false;
        };
        if backend.render_region(&page.content, &target, origin).is_err() {
            return false;
        }
        let view = target
            .texture()
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.insert_tile(device, key, size, view, TileKeepalive::Gpu(target))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tile_cpu(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        page: &Arc<Page>,
        key: TileKey,
        size: (u32, u32),
        dpi: f64,
        origin: (f64, f64),
    ) -> bool {
        let mut cpu = CpuRasterizer::new();
        let view = TileView {
            key,
            size_px: size,
            origin_px: origin,
            dpi,
        };
        let Ok(image) = cpu.rasterize(page, &view) else {
            return false;
        };

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("page.tile.cpu"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &image.data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.0 * 4),
                rows_per_image: Some(size.1),
            },
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
        );

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.insert_tile(device, key, size, view, TileKeepalive::Cpu(texture))
    }

    fn insert_tile(
        &mut self,
        device: &wgpu::Device,
        key: TileKey,
        size: (u32, u32),
        view: wgpu::TextureView,
        keepalive: TileKeepalive,
    ) -> bool {
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("page.tile.rect"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("page.tile.bind_group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        let bytes = size.0 as usize * size.1 as usize * 4 + 256;
        self.tiles.insert(
            key,
            TileEntry {
                bind_group,
                uniform,
                bytes,
                last_used: self.frame,
                _keepalive: keepalive,
            },
        );
        self.bytes += bytes;
        true
    }

    fn evict(&mut self) {
        if self.bytes <= TILE_BUDGET_BYTES {
            return;
        }
        let mut keys: Vec<TileKey> = self.tiles.keys().copied().collect();
        keys.sort_by_key(|key| self.tiles.get(key).map(|entry| entry.last_used).unwrap_or(0));
        for key in keys {
            if self.bytes <= TILE_BUDGET_BYTES {
                break;
            }
            if self.draw_list.contains(&key) {
                continue;
            }
            if let Some(entry) = self.tiles.remove(&key) {
                self.bytes = self.bytes.saturating_sub(entry.bytes);
            }
        }
    }

    fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        clip_bounds: &Rectangle<u32>,
    ) {
        if self.draw_list.is_empty() {
            return;
        }

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("page.tiles"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        pass.set_viewport(
            clip_bounds.x as f32,
            clip_bounds.y as f32,
            clip_bounds.width as f32,
            clip_bounds.height as f32,
            0.0,
            1.0,
        );
        pass.set_scissor_rect(
            clip_bounds.x,
            clip_bounds.y,
            clip_bounds.width,
            clip_bounds.height,
        );
        pass.set_pipeline(&self.blit);

        for key in &self.draw_list {
            let Some(entry) = self.tiles.get(key) else {
                continue;
            };
            pass.set_bind_group(0, &entry.bind_group, &[]);
            pass.draw(0..6, 0..1);
        }
    }
}
