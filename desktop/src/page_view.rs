//! iced shader primitive that blits page tiles coming from folio's wgpu backend.
//!
//! The UI thread computes tile placements ([`plan`](crate::plan)) and passes them here;
//! each placement becomes one textured quad. Tiles are cached as GPU textures (zero-copy:
//! folio renders directly into a texture that we sample), with an LRU budget.
//! Search/selection highlight rectangles are drawn as translucent quads on top.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use iced::Rectangle;
use iced::mouse;
use iced::wgpu;
use iced::widget::shader::{self, Viewport};

use ofdbox_folio::ir::Scene;
use ofdbox_folio::render::{WgpuBackend, WgpuContext, WgpuTarget, live_targets};
use ofdbox_reader_view::raster::wgpu::scene_supported_with;
use ofdbox_reader_view::{
    CpuRasterizer, TILE_PX, TileKey, TilePlacement, TileView, shared_image_budget,
};

/// Cache budget for tile textures (RGBA bytes plus per-tile overhead).
const DEFAULT_TILE_BUDGET_BYTES: usize = 48 * 1024 * 1024;

/// Estimated uniform buffer, bind group and view overhead per cached tile.
const TILE_OVERHEAD_BYTES: usize = 1024;

/// Hard cap on offscreen tile bundles retained outside the visible tile cache.
const TILE_BUNDLE_POOL_LIMIT: usize = 32;

/// The wgpu context built from iced's device/queue.
///
/// Other components (the document worker's preview pipeline) reuse it through
/// [`shared_wgpu_context`] instead of creating a second GPU device.
static SHARED_CONTEXT: OnceLock<Arc<WgpuContext>> = OnceLock::new();

thread_local! {
    /// CPU rasterizer for tiles the wgpu backend cannot draw.
    ///
    /// `vello_cpu`'s dispatcher is not `Sync`, so a pipeline cannot own it: iced stores
    /// pipelines in a shared renderer. The pipeline only ever renders on the render thread,
    /// so the rasterizer lives there and keeps its font/image caches across frames.
    static CPU_FALLBACK: std::cell::RefCell<Option<CpuRasterizer>> =
        const { std::cell::RefCell::new(None) };
}

/// Returns the wgpu context shared with iced, once the page pipeline has been created.
pub fn shared_wgpu_context() -> Option<Arc<WgpuContext>> {
    SHARED_CONTEXT.get().cloned()
}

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

/// Pointer position on a page, in page millimetres.
#[derive(Debug, Clone, Copy)]
pub struct PagePoint {
    pub page: usize,
    pub x_mm: f64,
    pub y_mm: f64,
    /// Pointer position inside the widget, in CSS px (used for panning and scrollbar drags).
    pub screen: (f32, f32),
}

/// Pointer phase for events that are not over a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerKind {
    Press,
    Move,
    Release,
}

/// Pointer events emitted by the page shader.
#[derive(Debug, Clone, Copy)]
pub enum PageEvent {
    Press(PagePoint),
    Move(PagePoint),
    Release(PagePoint),
    /// Raw pointer event inside the page area but not over a page (page margins, canvas gaps).
    Pointer(PointerKind, (f32, f32)),
}

/// A whole-page preview (low-resolution placeholder) drawn under the tiles.
#[derive(Clone)]
pub enum PreviewImage {
    /// Straight-alpha RGBA pixels uploaded into a texture by the UI.
    Rgba {
        /// Changes whenever new pixels arrive; used to invalidate the GPU texture.
        token: u64,
        /// NDC rect of the whole page: `[left, top, right, bottom]`.
        rect: [f32; 4],
        /// Image width in pixels.
        width: u32,
        /// Image height in pixels.
        height: u32,
        /// Straight-alpha RGBA pixels.
        rgba: std::sync::Arc<Vec<u8>>,
    },
    /// A texture rendered by folio on the shared wgpu device (no readback).
    Target {
        /// Changes whenever new pixels arrive; used to invalidate the GPU texture.
        token: u64,
        /// NDC rect of the whole page: `[left, top, right, bottom]`.
        rect: [f32; 4],
        /// Image width in pixels.
        width: u32,
        /// Image height in pixels.
        height: u32,
        /// Texture sub-rect to sample (fit-to-target centers the page).
        uv: [f32; 4],
        /// Rendered texture.
        target: std::sync::Arc<WgpuTarget>,
    },
}

impl PreviewImage {
    fn token(&self) -> u64 {
        match self {
            Self::Rgba { token, .. } | Self::Target { token, .. } => *token,
        }
    }

    fn rect(&self) -> [f32; 4] {
        match self {
            Self::Rgba { rect, .. } | Self::Target { rect, .. } => *rect,
        }
    }

    fn size(&self) -> (u32, u32) {
        match self {
            Self::Rgba { width, height, .. } | Self::Target { width, height, .. } => {
                (*width, *height)
            }
        }
    }

    /// Rect + UV sub-rect written to the blit uniform.
    fn uniform(&self) -> [f32; 8] {
        let rect = self.rect();
        let uv = match self {
            Self::Rgba { .. } => [0.0, 0.0, 1.0, 1.0],
            Self::Target { uv, .. } => *uv,
        };
        [
            rect[0], rect[1], rect[2], rect[3], uv[0], uv[1], uv[2], uv[3],
        ]
    }
}

impl std::fmt::Debug for PreviewImage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreviewImage")
            .field("token", &self.token())
            .field("rect", &self.rect())
            .field("size", &self.size())
            .finish()
    }
}

/// One highlight rectangle in NDC: `[left, top, right, bottom]` plus straight RGBA.
#[derive(Debug, Clone, Copy)]
pub struct OverlayQuad {
    pub rect: [f32; 4],
    pub color: [f32; 4],
}

/// One frame of the page view: where to draw tiles, and the parsed pages they belong to.
pub struct PageScene {
    pub placements: Vec<TilePlacement>,
    pub viewport_px: (u32, u32),
    pub pages: HashMap<u32, Arc<Scene>>,
    /// Ready-to-sample tile textures rendered by folio's pipeline (opt-in viewport path).
    pub tile_targets: HashMap<TileKey, Arc<WgpuTarget>>,
    /// When true, draw `tile_targets` instead of rendering tiles on the UI thread.
    pub pipeline_tiles: bool,
    pub overlays: Vec<OverlayQuad>,
    /// Page paper quads (NDC), drawn before the tiles so a page flip shows paper instead of the
    /// dark app background while the first tiles are still rendering.
    pub paper: Vec<[f32; 4]>,
    /// Optional whole-page preview drawn beneath the tiles.
    pub preview: Option<PreviewImage>,
    /// Device pixel ratio, used to turn cursor positions into page millimetres.
    pub dpr: f32,
    /// Increments whenever the tile cache must be dropped (new document, invalidation).
    pub session: u64,
    pub render_mode: RenderMode,
    /// Budget for cached tile textures in bytes (configurable; 48 MB by default).
    pub tile_budget_bytes: usize,
    /// Budget for decoded image textures in the wgpu backend, in bytes.
    pub image_cache_bytes: usize,
    /// Pause new tile rasterization while the user drags the scrollbar.
    pub suspended: bool,
}

impl<Message> shader::Program<Message> for PageScene
where
    Message: From<PageEvent>,
{
    type State = ();
    type Primitive = PagePrimitive;

    fn update(
        &self,
        _state: &mut Self::State,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<shader::Action<Message>> {
        let iced::Event::Mouse(mouse_event) = event else {
            return None;
        };
        let (kind, page_event) = match mouse_event {
            mouse::Event::ButtonPressed(mouse::Button::Left) => (
                PointerKind::Press,
                self.page_point(bounds, cursor).map(PageEvent::Press),
            ),
            mouse::Event::CursorMoved { .. } => (
                PointerKind::Move,
                self.page_point(bounds, cursor).map(PageEvent::Move),
            ),
            mouse::Event::ButtonReleased(mouse::Button::Left) => (
                PointerKind::Release,
                self.page_point(bounds, cursor).map(PageEvent::Release),
            ),
            _ => return None,
        };
        // Always report the pointer, even outside a page: the hand tool pans the whole canvas.
        let page_event = page_event.unwrap_or_else(|| {
            let screen = cursor.position().map_or((0.0, 0.0), |position| {
                (position.x - bounds.x, position.y - bounds.y)
            });
            PageEvent::Pointer(kind, screen)
        });
        Some(shader::Action::publish(Message::from(page_event)))
    }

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
            tile_targets: self.tile_targets.clone(),
            pipeline_tiles: self.pipeline_tiles,
            overlays: self.overlays.clone(),
            paper: self.paper.clone(),
            preview: self.preview.clone(),
            session: self.session,
            render_mode: self.render_mode,
            tile_budget_bytes: self.tile_budget_bytes,
            image_cache_bytes: self.image_cache_bytes,
            suspended: self.suspended,
        }
    }
}

#[derive(Debug)]
pub struct PagePrimitive {
    placements: Vec<TilePlacement>,
    viewport_px: (u32, u32),
    pages: HashMap<u32, Arc<Scene>>,
    tile_targets: HashMap<TileKey, Arc<WgpuTarget>>,
    pipeline_tiles: bool,
    overlays: Vec<OverlayQuad>,
    paper: Vec<[f32; 4]>,
    preview: Option<PreviewImage>,
    session: u64,
    render_mode: RenderMode,
    tile_budget_bytes: usize,
    image_cache_bytes: usize,
    suspended: bool,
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
            &self.tile_targets,
            self.pipeline_tiles,
            &self.overlays,
            &self.paper,
            self.preview.as_ref(),
            self.session,
            self.render_mode,
            self.tile_budget_bytes,
            self.image_cache_bytes,
            self.suspended,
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

impl PageScene {
    /// Cursor position inside the shader widget -> page millimetres, when over a tile.
    fn page_point(&self, bounds: Rectangle, cursor: mouse::Cursor) -> Option<PagePoint> {
        let position = cursor.position()?;
        let device_x = (position.x - bounds.x) * self.dpr;
        let device_y = (position.y - bounds.y) * self.dpr;
        for placement in &self.placements {
            let x0 = placement.x as f32;
            let y0 = placement.y as f32;
            let x1 = x0 + placement.width as f32;
            let y1 = y0 + placement.height as f32;
            if device_x < x0 || device_y < y0 || device_x >= x1 || device_y >= y1 {
                continue;
            }
            let dpi = placement.key.dpi as f32;
            let page_x = (placement.key.col * TILE_PX) as f32 + (device_x - x0);
            let page_y = (placement.key.row * TILE_PX) as f32 + (device_y - y0);
            return Some(PagePoint {
                page: placement.key.page as usize,
                x_mm: f64::from(page_x) * 25.4 / f64::from(dpi),
                y_mm: f64::from(page_y) * 25.4 / f64::from(dpi),
                screen: (position.x - bounds.x, position.y - bounds.y),
            });
        }
        None
    }
}

struct PreviewEntry {
    token: u64,
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    _keepalive: PreviewKeepalive,
}

#[allow(dead_code)]
enum PreviewKeepalive {
    /// Texture uploaded from RGBA pixels.
    Rgba(wgpu::Texture),
    /// Texture rendered by folio on the shared device.
    Target(std::sync::Arc<WgpuTarget>),
}

struct TileEntry {
    bind_group: wgpu::BindGroup,
    /// NDC rect of the tile: (left, top, right, bottom).
    uniform: wgpu::Buffer,
    bytes: usize,
    last_used: u64,
    _keepalive: TileKeepalive,
}

/// A reusable tile target together with its uniform buffer and bind group.
struct TileBundle {
    target: WgpuTarget,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

/// Cumulative tile resource creation counters.
#[derive(Default)]
struct TileCounters {
    targets_created: u64,
    targets_reused: u64,
    cpu_textures_created: u64,
    uniforms_created: u64,
    bind_groups_created: u64,
    targets_dropped: u64,
}

#[allow(dead_code)]
enum TileKeepalive {
    Gpu(WgpuTarget),
    Cpu(wgpu::Texture),
    External(Arc<WgpuTarget>),
}

/// One overlay vertex: NDC position plus straight RGBA.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct OverlayVertex {
    position: [f32; 2],
    color: [f32; 4],
}

pub struct PagePipeline {
    blit: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    overlay: wgpu::RenderPipeline,
    overlay_buffer: Option<wgpu::Buffer>,
    overlay_vertices: u32,
    paper_buffer: Option<wgpu::Buffer>,
    paper_vertices: u32,
    preview: Option<PreviewEntry>,
    context: Option<Arc<WgpuContext>>,
    backend: Option<WgpuBackend>,
    tiles: HashMap<TileKey, TileEntry>,
    /// Reusable tile target + uniform + bind group bundles.
    tile_bundles: HashMap<(u32, u32, u64), Vec<TileBundle>>,
    pooled_tile_bundles: usize,
    counters: TileCounters,
    bytes: usize,
    tile_budget: usize,
    image_cache_bytes: usize,
    frame: u64,
    draw_list: Vec<TileKey>,
    identity: Option<(u64, u8)>,
}

impl shader::Pipeline for PagePipeline {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("page.blit.shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(include_str!("page.wgsl"))),
        });
        let overlay_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("page.overlay.shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(include_str!(
                "overlay.wgsl"
            ))),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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

        let overlay_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("page.overlay.pipeline_layout"),
            bind_group_layouts: &[],
            push_constant_ranges: &[],
        });
        let overlay = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("page.overlay.pipeline"),
            layout: Some(&overlay_layout),
            vertex: wgpu::VertexState {
                module: &overlay_shader,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<OverlayVertex>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 0,
                            shader_location: 0,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 8,
                            shader_location: 1,
                        },
                    ],
                }],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &overlay_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview: None,
            cache: None,
        });

        let context = Arc::new(WgpuContext::from_device_queue(
            device.clone(),
            queue.clone(),
        ));
        let _ = SHARED_CONTEXT.set(Arc::clone(&context));

        Self {
            blit,
            bind_group_layout,
            sampler,
            overlay,
            overlay_buffer: None,
            overlay_vertices: 0,
            paper_buffer: None,
            paper_vertices: 0,
            preview: None,
            context: Some(context),
            backend: None,
            tiles: HashMap::new(),
            tile_bundles: HashMap::new(),
            pooled_tile_bundles: 0,
            counters: TileCounters::default(),
            bytes: 0,
            tile_budget: DEFAULT_TILE_BUDGET_BYTES,
            image_cache_bytes: 64 * 1024 * 1024,
            frame: 0,
            draw_list: Vec::new(),
            identity: None,
        }
    }
}

impl PagePipeline {
    fn ensure_backend(&mut self, _device: &wgpu::Device, _queue: &wgpu::Queue) -> bool {
        if self.backend.is_none()
            && let Some(context) = self.context.as_ref()
        {
            let options = ofdbox_folio::render::WgpuOptions {
                max_image_cache_bytes: self.image_cache_bytes,
                ..ofdbox_folio::render::WgpuOptions::default()
            };
            self.backend = WgpuBackend::from_shared_with_options_and_budget(
                Arc::clone(context),
                options,
                Some(shared_image_budget()),
            )
            .ok();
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
        pages: &HashMap<u32, Arc<Scene>>,
        tile_targets: &HashMap<TileKey, Arc<WgpuTarget>>,
        pipeline_tiles: bool,
        overlays: &[OverlayQuad],
        paper: &[[f32; 4]],
        preview: Option<&PreviewImage>,
        session: u64,
        render_mode: RenderMode,
        tile_budget_bytes: usize,
        image_cache_bytes: usize,
        suspended: bool,
    ) {
        let mode_byte = match render_mode {
            RenderMode::Gpu => 0,
            RenderMode::Cpu => 1,
        };
        let identity = (session, mode_byte);
        if self.identity != Some(identity) {
            let old_tiles = std::mem::take(&mut self.tiles);
            for (_, entry) in old_tiles {
                self.recycle_tile_entry(entry);
            }
            self.tile_bundles.clear();
            self.pooled_tile_bundles = 0;
            self.bytes = 0;
            self.preview = None;
            // Asset ids restart per document, so a cached fallback rasterizer must not
            // outlive the session whose fonts/images it decoded.
            CPU_FALLBACK.with(|slot| *slot.borrow_mut() = None);
            self.identity = Some(identity);
        }
        if !self.ensure_backend(device, queue) {
            self.draw_list.clear();
            self.overlay_vertices = 0;
            return;
        }

        self.tile_budget = tile_budget_bytes;
        if self.image_cache_bytes != image_cache_bytes {
            // Recreate the backend so its decoded-image cache adopts the new limit.
            self.backend = None;
            self.image_cache_bytes = image_cache_bytes;
        }
        self.frame += 1;
        let started = Instant::now();
        let mut draw_list = Vec::with_capacity(placements.len());
        let mut rendered = 0usize;
        let viewport_width = viewport_px.0.max(1) as f32;
        let viewport_height = viewport_px.1.max(1) as f32;

        for placement in placements {
            let key = placement.key;
            if pipeline_tiles {
                let Some(target) = tile_targets.get(&key) else {
                    continue;
                };
                if !self.ensure_external_tile(device, key, target) {
                    continue;
                }
            } else if !self.tiles.contains_key(&key) {
                if suspended {
                    continue;
                }
                let Some(scene) = pages.get(&key.page) else {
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
                        self.render_tile_cpu(device, queue, scene, key, size, dpi, origin)
                    }
                    RenderMode::Gpu => {
                        self.render_tile_gpu(device, queue, scene, key, size, dpi, origin)
                            || self.render_tile_cpu(device, queue, scene, key, size, dpi, origin)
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
                    bytemuck::cast_slice(&[left, top, right, bottom, 0.0, 0.0, 1.0, 1.0]),
                );
            }
            draw_list.push(key);
        }

        self.draw_list = draw_list;
        self.evict();

        // Paper rectangles: drawn in the tile pass before anything else, so a page flip shows
        // paper immediately instead of the dark app background.
        let mut paper_vertices = Vec::with_capacity(paper.len() * 6);
        for rect in paper {
            let [left, top, right, bottom] = *rect;
            let color = [0.988, 0.988, 0.98, 1.0];
            let a = OverlayVertex {
                position: [left, top],
                color,
            };
            let b = OverlayVertex {
                position: [right, top],
                color,
            };
            let c = OverlayVertex {
                position: [right, bottom],
                color,
            };
            let d = OverlayVertex {
                position: [left, bottom],
                color,
            };
            paper_vertices.extend_from_slice(&[a, b, c, a, c, d]);
        }
        self.paper_vertices = paper_vertices.len() as u32;
        if !paper_vertices.is_empty() {
            let bytes = bytemuck::cast_slice(&paper_vertices);
            let needed = bytes.len() as wgpu::BufferAddress;
            let recreate = self
                .paper_buffer
                .as_ref()
                .map_or(true, |buffer| buffer.size() < needed);
            if recreate {
                self.paper_buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("page.paper.vertices"),
                    size: needed.max(64),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            }
            if let Some(buffer) = self.paper_buffer.as_ref() {
                queue.write_buffer(buffer, 0, bytes);
            }
        }

        // Overlay geometry: two triangles per rectangle.
        let mut vertices = Vec::with_capacity(overlays.len() * 6);
        for quad in overlays {
            let [left, top, right, bottom] = quad.rect;
            let a = OverlayVertex {
                position: [left, top],
                color: quad.color,
            };
            let b = OverlayVertex {
                position: [right, top],
                color: quad.color,
            };
            let c = OverlayVertex {
                position: [right, bottom],
                color: quad.color,
            };
            let d = OverlayVertex {
                position: [left, bottom],
                color: quad.color,
            };
            vertices.extend_from_slice(&[a, b, c, a, c, d]);
        }
        self.overlay_vertices = vertices.len() as u32;
        if !vertices.is_empty() {
            let bytes = bytemuck::cast_slice(&vertices);
            let needed = bytes.len() as wgpu::BufferAddress;
            let recreate = self
                .overlay_buffer
                .as_ref()
                .map_or(true, |buffer| buffer.size() < needed);
            if recreate {
                self.overlay_buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("page.overlay.vertices"),
                    size: needed.max(64),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            }
            if let Some(buffer) = self.overlay_buffer.as_ref() {
                queue.write_buffer(buffer, 0, bytes);
            }
        }

        if let Some(image) = preview {
            let stale = self
                .preview
                .as_ref()
                .is_none_or(|entry| entry.token != image.token());
            if stale {
                let (view, keepalive) = match image {
                    PreviewImage::Rgba {
                        width,
                        height,
                        rgba,
                        ..
                    } => {
                        let texture = device.create_texture(&wgpu::TextureDescriptor {
                            label: Some("page.preview"),
                            size: wgpu::Extent3d {
                                width: (*width).max(1),
                                height: (*height).max(1),
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            usage: wgpu::TextureUsages::TEXTURE_BINDING
                                | wgpu::TextureUsages::COPY_DST,
                            view_formats: &[],
                        });
                        queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: &texture,
                                mip_level: 0,
                                origin: wgpu::Origin3d::ZERO,
                                aspect: wgpu::TextureAspect::All,
                            },
                            rgba.as_slice(),
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some((*width).max(1) * 4),
                                rows_per_image: Some((*height).max(1)),
                            },
                            wgpu::Extent3d {
                                width: (*width).max(1),
                                height: (*height).max(1),
                                depth_or_array_layers: 1,
                            },
                        );
                        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                        (view, PreviewKeepalive::Rgba(texture))
                    }
                    PreviewImage::Target { target, .. } => {
                        let view = target
                            .texture()
                            .create_view(&wgpu::TextureViewDescriptor::default());
                        (
                            view,
                            PreviewKeepalive::Target(std::sync::Arc::clone(target)),
                        )
                    }
                };
                let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("page.preview.rect"),
                    size: 32,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("page.preview.bind_group"),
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
                self.preview = Some(PreviewEntry {
                    token: image.token(),
                    bind_group,
                    uniform,
                    _keepalive: keepalive,
                });
            }
            if let Some(entry) = self.preview.as_ref() {
                queue.write_buffer(&entry.uniform, 0, bytemuck::cast_slice(&image.uniform()));
            }
        } else {
            self.preview = None;
        }

        if rendered > 0 {
            eprintln!(
                "tiles: rendered {rendered}, visible {}, cached {} ({:.1} MB), {:.0} ms",
                self.draw_list.len(),
                self.tiles.len(),
                self.bytes as f64 / (1024.0 * 1024.0),
                started.elapsed().as_millis()
            );
            if std::env::var_os("OFDBOX_MEM_DEBUG").is_some() {
                eprintln!(
                    "[gpu] live_targets={} backend={:?}",
                    live_targets(),
                    self.backend.as_ref().map(WgpuBackend::cache_stats_detailed)
                );
                eprintln!(
                    "[tiles] targets_created={} reused={} dropped={} pooled={} cpu_textures_created={} uniforms={} bind_groups={} cached={} bytes={}",
                    self.counters.targets_created,
                    self.counters.targets_reused,
                    self.counters.targets_dropped,
                    self.pooled_tile_bundles,
                    self.counters.cpu_textures_created,
                    self.counters.uniforms_created,
                    self.counters.bind_groups_created,
                    self.tiles.len(),
                    self.bytes
                );
            }
        }
    }

    fn ensure_external_tile(
        &mut self,
        device: &wgpu::Device,
        key: TileKey,
        target: &Arc<WgpuTarget>,
    ) -> bool {
        if let Some(entry) = self.tiles.get(&key) {
            if let TileKeepalive::External(existing) = &entry._keepalive {
                if Arc::ptr_eq(existing, target) {
                    return true;
                }
            }
        }
        if let Some(entry) = self.tiles.remove(&key) {
            self.recycle_tile_entry(entry);
        }
        let size = (target.width(), target.height());
        let view = target.view().clone();
        self.insert_tile(
            device,
            key,
            size,
            view,
            TileKeepalive::External(Arc::clone(target)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tile_gpu(
        &mut self,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        scene: &Arc<Scene>,
        key: TileKey,
        size: (u32, u32),
        dpi: f64,
        origin: (f64, f64),
    ) -> bool {
        let Some(context) = self.context.clone() else {
            return false;
        };
        let supported = {
            let Some(backend) = self.backend.as_ref() else {
                return false;
            };
            scene_supported_with(scene, &backend.capabilities())
        };
        if !supported {
            return false;
        }
        let bundle = match self.take_tile_bundle(size, dpi) {
            Some(bundle) => bundle,
            None => {
                let Some(bundle) = self.create_tile_bundle(&context, size, dpi) else {
                    return false;
                };
                bundle
            }
        };
        let Some(backend) = self.backend.as_ref() else {
            return false;
        };
        if backend
            .render_region(scene, &bundle.target, origin)
            .is_err()
        {
            return false;
        }
        self.insert_tile_bundle(key, size, bundle)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tile_cpu(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Arc<Scene>,
        key: TileKey,
        size: (u32, u32),
        dpi: f64,
        origin: (f64, f64),
    ) -> bool {
        let view = TileView {
            key,
            size_px: size,
            origin_px: origin,
            dpi,
        };
        let image = {
            let cached = CPU_FALLBACK.with(|slot| slot.borrow_mut().take());
            let mut cpu =
                cached.unwrap_or_else(|| CpuRasterizer::with_shared_budget(shared_image_budget()));
            let rasterized = cpu.rasterize_scene(scene, &view);
            CPU_FALLBACK.with(|slot| *slot.borrow_mut() = Some(cpu));
            let Ok(image) = rasterized else {
                return false;
            };
            image
        };

        self.counters.cpu_textures_created += 1;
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

    fn take_tile_bundle(&mut self, size: (u32, u32), dpi: f64) -> Option<TileBundle> {
        let key = (size.0, size.1, dpi.to_bits());
        let bundle = self.tile_bundles.get_mut(&key)?.pop();
        if bundle.is_some() {
            self.pooled_tile_bundles = self.pooled_tile_bundles.saturating_sub(1);
            self.counters.targets_reused += 1;
        }
        bundle
    }

    fn create_tile_bundle(
        &mut self,
        context: &WgpuContext,
        size: (u32, u32),
        dpi: f64,
    ) -> Option<TileBundle> {
        let target = WgpuTarget::from_pixels(context, size.0, size.1, dpi).ok()?;
        self.counters.targets_created += 1;
        self.counters.uniforms_created += 1;
        let uniform = context.device().create_buffer(&wgpu::BufferDescriptor {
            label: Some("page.tile.rect"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.counters.bind_groups_created += 1;
        let bind_group = context
            .device()
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("page.tile.bind_group"),
                layout: &self.bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(target.view()),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
        Some(TileBundle {
            target,
            uniform,
            bind_group,
        })
    }

    fn recycle_tile_entry(&mut self, entry: TileEntry) {
        self.bytes = self.bytes.saturating_sub(entry.bytes);
        if let TileKeepalive::Gpu(target) = entry._keepalive {
            self.counters.targets_dropped += 1;
            let key = (target.width(), target.height(), target.dpi().to_bits());
            let pool = self.tile_bundles.entry(key).or_default();
            if pool.len() < 8 && self.pooled_tile_bundles < TILE_BUNDLE_POOL_LIMIT {
                pool.push(TileBundle {
                    target,
                    uniform: entry.uniform,
                    bind_group: entry.bind_group,
                });
                self.pooled_tile_bundles += 1;
            }
        }
    }

    fn insert_tile_bundle(&mut self, key: TileKey, size: (u32, u32), bundle: TileBundle) -> bool {
        let bytes = size.0 as usize * size.1 as usize * 4 + TILE_OVERHEAD_BYTES;
        if let Some(old) = self.tiles.remove(&key) {
            self.recycle_tile_entry(old);
        }
        self.tiles.insert(
            key,
            TileEntry {
                bind_group: bundle.bind_group,
                uniform: bundle.uniform,
                bytes,
                last_used: self.frame,
                _keepalive: TileKeepalive::Gpu(bundle.target),
            },
        );
        self.bytes += bytes;
        true
    }

    fn insert_tile(
        &mut self,
        device: &wgpu::Device,
        key: TileKey,
        size: (u32, u32),
        view: wgpu::TextureView,
        keepalive: TileKeepalive,
    ) -> bool {
        self.counters.uniforms_created += 1;
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("page.tile.rect"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.counters.bind_groups_created += 1;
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

        let bytes = size.0 as usize * size.1 as usize * 4 + TILE_OVERHEAD_BYTES;
        if let Some(old) = self.tiles.remove(&key) {
            self.recycle_tile_entry(old);
        }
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
        if self.bytes <= self.tile_budget {
            return;
        }
        let mut keys: Vec<TileKey> = self.tiles.keys().copied().collect();
        keys.sort_by_key(|key| {
            self.tiles
                .get(key)
                .map(|entry| entry.last_used)
                .unwrap_or(0)
        });
        for key in keys {
            if self.bytes <= self.tile_budget {
                break;
            }
            if self.draw_list.contains(&key) {
                continue;
            }
            if let Some(entry) = self.tiles.remove(&key) {
                self.recycle_tile_entry(entry);
            }
        }
    }

    fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        clip_bounds: &Rectangle<u32>,
    ) {
        // Paper is drawn inside the tile pass, so the pass must also start while a page flip has
        // neither tiles nor a preview yet; otherwise the dark app background shows through for a
        // few hundred milliseconds.
        if !self.draw_list.is_empty() || self.preview.is_some() || self.paper_vertices > 0 {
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

            if self.paper_vertices > 0
                && let Some(buffer) = self.paper_buffer.as_ref()
            {
                pass.set_pipeline(&self.overlay);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..self.paper_vertices, 0..1);
                pass.set_pipeline(&self.blit);
            }

            if let Some(preview) = self.preview.as_ref() {
                pass.set_bind_group(0, &preview.bind_group, &[]);
                pass.draw(0..6, 0..1);
            }

            for key in &self.draw_list {
                let Some(entry) = self.tiles.get(key) else {
                    continue;
                };
                pass.set_bind_group(0, &entry.bind_group, &[]);
                pass.draw(0..6, 0..1);
            }
        }

        if self.overlay_vertices > 0
            && let Some(buffer) = self.overlay_buffer.as_ref()
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("page.overlays"),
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
            pass.set_pipeline(&self.overlay);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..self.overlay_vertices, 0..1);
        }
    }
}
