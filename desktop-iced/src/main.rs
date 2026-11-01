//! desktop-iced：打开文档 + wgpu 渲染页面（共享 iced 的 wgpu 27 设备，零拷贝）。
//!
//! 用法：
//! ```powershell
//! cargo run -p ofdbox-reader-desktop-iced            # 从「打开文件」按钮选择文档
//! cargo run -p ofdbox-reader-desktop-iced -- <文档路径> [起始页码]
//! ```
//!
//! 渲染链路：
//! ```text
//! iced 的 wgpu 27 device/queue
//!   └─ WgpuContext::from_device_queue        （与 iced 共享同一个 GPU 设备）
//!        └─ WgpuBackend::render_region       （folio 的 wgpu compute 后端）
//!             └─ WgpuTarget 纹理            （页面渲染结果，Rgba8Unorm）
//!                  └─ 自定义 shader 原语     （在全屏四边形上采样，贴进 iced 的目标纹理）
//! ```
//! 整个过程没有 CPU 回读。
//!
//! 键盘：←/PageUp 上一页，→/PageDown/Space/Enter 下一页，+/- 缩放，r 重新打开。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use iced::keyboard;
use iced::mouse;
use iced::widget::shader;
use iced::widget::shader::Viewport;
use iced::widget::{button, column, container, row, text, toggler, Space};
use iced::wgpu;
use iced::{Alignment, Element, Length, Rectangle, Subscription};

use ofdbox_folio::ir::Page;
use ofdbox_folio::render::{WgpuBackend, WgpuContext, WgpuTarget};
use ofdbox_reader_view::raster::wgpu::scene_supported_with;
use ofdbox_reader_view::{CpuRasterizer, ViewCore, dpi_bucket, page_device_size};

const MIN_ZOOM: f64 = 0.5;
const MAX_ZOOM: f64 = 4.0;

/// 页面渲染后端选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenderMode {
    /// folio wgpu 后端（共享 iced 设备）；页面含图片/混合模式时自动回退 CPU。
    Gpu,
    /// 强制 vello_cpu 渲染。
    Cpu,
}

impl RenderMode {
    fn label(self) -> &'static str {
        match self {
            Self::Gpu => "GPU 渲染（零拷贝，不支持时回退 CPU）",
            Self::Cpu => "CPU 渲染（vello_cpu）",
        }
    }
}

fn main() -> iced::Result {
    let mut args = std::env::args().skip(1);
    let path = args.next().map(PathBuf::from);
    let start_page = args
        .next()
        .and_then(|value| value.parse::<usize>().ok())
        .map(|page| page.saturating_sub(1))
        .unwrap_or(0);

    iced::application(move || App::new(path.clone(), start_page), update, view)
        .title("OFDBox Reader · iced + wgpu（共享设备）")
        .window_size((1100.0, 820.0))
        .subscription(subscription)
        .run()
}

// ==================== 应用状态 ====================

struct App {
    path: Option<PathBuf>,
    core: Option<ViewCore>,
    page: usize,
    page_count: usize,
    zoom: f64,
    render_mode: RenderMode,
    scene: Option<Arc<Page>>,
    scene_mm: (f64, f64),
    status: String,
}

#[derive(Debug, Clone)]
enum Message {
    OpenFile,
    PrevPage,
    NextPage,
    ZoomIn,
    ZoomOut,
    Reload,
    SetGpu(bool),
    Key(keyboard::Event),
}

impl App {
    fn new(path: Option<PathBuf>, start_page: usize) -> Self {
        let mut app = Self {
            path,
            core: None,
            page: start_page,
            page_count: 0,
            zoom: 1.0,
            render_mode: RenderMode::Gpu,
            scene: None,
            scene_mm: (0.0, 0.0),
            status: String::new(),
        };
        app.open();
        app
    }

    fn open(&mut self) {
        let Some(path) = self.path.clone() else {
            self.status =
                "点击「打开文件」选择文档（支持 .ofd / .pdf / .docx；也可以拖入命令行参数）".into();
            return;
        };
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.status = format!("读取失败 {path:?}：{error}");
                return;
            }
        };

        let mut core = ViewCore::new();
        match core.open_bytes(bytes) {
            Ok(count) => {
                self.core = Some(core);
                self.page_count = count;
                if self.page >= count {
                    self.page = 0;
                }
                self.load_scene();
            }
            Err(error) => self.status = format!("打开失败：{error}"),
        }
    }

    /// 把当前页读取成 `Arc<Page>`，交给 iced 的自定义 shader 原语渲染。
    fn load_scene(&mut self) {
        let Some(core) = self.core.as_mut() else {
            return;
        };
        if self.page >= core.page_count() {
            return;
        }

        let started = Instant::now();
        match core.page(self.page) {
            Ok(page) => {
                self.scene = Some(page);
                self.scene_mm = core.page_sizes()[self.page];
                let file_name = self
                    .path
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.status = format!(
                    "{file_name} · 第 {}/{} 页 · {:.0}×{:.0} mm · 加载 {:.0} ms",
                    self.page + 1,
                    self.page_count,
                    self.scene_mm.0,
                    self.scene_mm.1,
                    started.elapsed().as_millis()
                );
            }
            Err(error) => self.status = format!("页面加载失败：{error}"),
        }
    }
}

fn update(app: &mut App, message: Message) {
    match message {
        Message::SetGpu(gpu) => {
            app.render_mode = if gpu { RenderMode::Gpu } else { RenderMode::Cpu };
        }
        Message::OpenFile => {
            let picked = rfd::FileDialog::new()
                .add_filter("文档", &["ofd", "pdf", "docx"])
                .add_filter("所有文件", &["*"])
                .set_title("打开文档")
                .pick_file();
            if let Some(path) = picked {
                app.path = Some(path);
                app.open();
            }
        }
        Message::PrevPage => {
            if app.page > 0 {
                app.page -= 1;
                app.load_scene();
            }
        }
        Message::NextPage => {
            if app.page + 1 < app.page_count {
                app.page += 1;
                app.load_scene();
            }
        }
        Message::ZoomIn => {
            app.zoom = (app.zoom * 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
            app.load_scene();
        }
        Message::ZoomOut => {
            app.zoom = (app.zoom / 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
            app.load_scene();
        }
        Message::Reload => app.open(),
        Message::Key(event) => {
            use keyboard::key::Named;
            if let keyboard::Event::KeyPressed { key, .. } = event {
                match key.as_ref() {
                    keyboard::Key::Named(Named::ArrowLeft | Named::PageUp) => {
                        update(app, Message::PrevPage)
                    }
                    keyboard::Key::Named(
                        Named::ArrowRight | Named::PageDown | Named::Space | Named::Enter,
                    ) => update(app, Message::NextPage),
                    keyboard::Key::Character(character) if matches!(character, "+" | "=") => {
                        update(app, Message::ZoomIn)
                    }
                    keyboard::Key::Character(character) if character == "-" => {
                        update(app, Message::ZoomOut)
                    }
                    keyboard::Key::Character(character) if character == "r" => {
                        update(app, Message::Reload)
                    }
                    _ => {}
                }
            }
        }
    }
}

fn subscription(_app: &App) -> Subscription<Message> {
    keyboard::listen().map(Message::Key)
}

fn view(app: &App) -> Element<'_, Message> {
    let stage: Element<'_, Message> = match &app.scene {
        Some(page) => shader(PageScene {
            page: Arc::clone(page),
            page_mm: app.scene_mm,
            zoom: app.zoom,
            render_mode: app.render_mode,
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .into(),
        None => container(text(&app.status).size(16))
            .center(Length::Fill)
            .into(),
    };

    let file_name = app
        .path
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "未打开文档".to_owned());

    let toolbar = row![
        button(text("打开文件").size(14))
            .padding([6, 14])
            .on_press(Message::OpenFile),
        Space::new().width(12.0),
        button(text("上一页").size(13))
            .padding([5, 10])
            .on_press(Message::PrevPage),
        button(text("下一页").size(13))
            .padding([5, 10])
            .on_press(Message::NextPage),
        button(text("放大").size(13))
            .padding([5, 10])
            .on_press(Message::ZoomIn),
        button(text("缩小").size(13))
            .padding([5, 10])
            .on_press(Message::ZoomOut),
        Space::new().width(10.0),
        toggler(matches!(app.render_mode, RenderMode::Gpu))
            .label("GPU 渲染")
            .on_toggle(Message::SetGpu),
        Space::new().width(Length::Fill),
        text(file_name).size(13),
    ]
    .align_y(Alignment::Center)
    .padding([6, 8])
    .spacing(4);

    column![
        toolbar,
        container(stage)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(8),
        container(
            text(format!("{} · {}", app.status, app.render_mode.label())).size(13)
        )
        .padding(6),
    ]
    .into()
}

// ==================== iced 自定义 shader 原语 ====================

struct PageScene {
    page: Arc<Page>,
    page_mm: (f64, f64),
    zoom: f64,
    render_mode: RenderMode,
}

impl shader::Program<Message> for PageScene {
    type State = ();
    type Primitive = PagePrimitive;

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        PagePrimitive {
            page: Arc::clone(&self.page),
            page_mm: self.page_mm,
            zoom: self.zoom,
            render_mode: self.render_mode,
        }
    }
}

#[derive(Debug)]
struct PagePrimitive {
    page: Arc<Page>,
    page_mm: (f64, f64),
    zoom: f64,
    render_mode: RenderMode,
}

impl shader::Primitive for PagePrimitive {
    type Pipeline = PagePipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        pipeline.prepare_page(
            device,
            queue,
            &self.page,
            self.page_mm,
            self.zoom,
            self.render_mode,
            bounds,
            viewport,
        );
    }

    fn render(
        &self,
        pipeline: &Self::Pipeline,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        clip_bounds: &Rectangle<u32>,
    ) {
        let Some(bind_group) = pipeline.bind_group.as_ref() else {
            return;
        };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("page.blit"),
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
        pass.set_pipeline(&pipeline.blit);
        pass.set_bind_group(0, bind_group, &[]);
        pass.draw(0..6, 0..1);
    }
}

// ==================== wgpu 管线 ====================

#[derive(Clone, Copy, PartialEq, Eq)]
struct CacheKey {
    /// 页面 identity（`Arc::as_ptr`）。
    page: usize,
    dpi: u32,
    width: u32,
    height: u32,
    /// 0 = GPU，1 = CPU；切换后端时据此重新渲染。
    render_mode: u8,
}

struct PagePipeline {
    blit: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    globals: wgpu::Buffer,
    bind_group: Option<wgpu::BindGroup>,
    texture_size: (u32, u32),
    cached: Option<CacheKey>,
    /// 与 iced 共享的 wgpu 上下文（wgpu 27）。
    context: Option<Arc<WgpuContext>>,
    backend: Option<WgpuBackend>,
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

        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("page.blit.globals"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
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
            globals,
            bind_group: None,
            texture_size: (0, 0),
            cached: None,
            context: None,
            backend: None,
        }
    }
}

impl PagePipeline {
    fn write_globals(&self, queue: &wgpu::Queue, scale_x: f32, scale_y: f32) {
        queue.write_buffer(
            &self.globals,
            0,
            bytemuck::cast_slice(&[scale_x, scale_y, 0.0_f32, 0.0]),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_page(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        page: &Arc<Page>,
        page_mm: (f64, f64),
        zoom: f64,
        render_mode: RenderMode,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let (width_mm, height_mm) = page_mm;
        if !(width_mm > 0.0 && height_mm > 0.0) {
            return;
        }

        let scale = viewport.scale_factor();
        let widget_width = (bounds.width * scale).max(1.0);
        let widget_height = (bounds.height * scale).max(1.0);

        // 按控件大小选择一个能让整页放得下的 DPI，再乘缩放系数
        let fit_dpi = (widget_width * 25.4 / width_mm as f32)
            .min(widget_height * 25.4 / height_mm as f32)
            * zoom as f32;
        let dpi = f64::from(fit_dpi.clamp(16.0, 400.0));
        let (texture_width, texture_height) = page_device_size(page_mm, dpi);

        // 1:1 像素映射：纹理像素 / 控件物理像素
        self.write_globals(
            queue,
            texture_width as f32 / widget_width,
            texture_height as f32 / widget_height,
        );

        let key = CacheKey {
            page: Arc::as_ptr(page) as usize,
            dpi: dpi_bucket(dpi),
            width: texture_width,
            height: texture_height,
            render_mode: match render_mode {
                RenderMode::Gpu => 0,
                RenderMode::Cpu => 1,
            },
        };
        if self.cached == Some(key) && self.bind_group.is_some() {
            return;
        }

        let started = Instant::now();
        let mut backend_label = match render_mode {
            RenderMode::Gpu => "GPU（零拷贝）",
            RenderMode::Cpu => "CPU（手动）",
        };
        let view = match render_mode {
            RenderMode::Cpu => match self.render_cpu(device, queue, page, dpi) {
                Some(view) => view,
                None => {
                    eprintln!("CPU 渲染失败");
                    return;
                }
            },
            RenderMode::Gpu => match self.render_gpu(device, queue, page, dpi, texture_width, texture_height) {
                Some(view) => view,
                None => {
                    backend_label = "CPU 回退";
                    match self.render_cpu(device, queue, page, dpi) {
                        Some(view) => view,
                        None => {
                            eprintln!("页面渲染失败：wgpu 与 CPU 都没有产出");
                            return;
                        }
                    }
                }
            },
        };

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("page.blit.bind_group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.globals.as_entire_binding(),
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

        self.bind_group = Some(bind_group);
        self.texture_size = (texture_width, texture_height);
        self.cached = Some(key);

        eprintln!(
            "渲染页面：{backend_label} · {texture_width}×{texture_height} · {dpi:.0} DPI · {:.0} ms（无回读）",
            started.elapsed().as_millis()
        );
    }

    /// 用 folio 的 wgpu 后端渲染到纹理（共享 iced 的 device/queue，不回读）。
    fn render_gpu(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        page: &Arc<Page>,
        dpi: f64,
        texture_width: u32,
        texture_height: u32,
    ) -> Option<wgpu::TextureView> {
        if self.context.is_none() {
            let context = Arc::new(WgpuContext::from_device_queue(
                device.clone(),
                queue.clone(),
            ));
            self.backend = WgpuBackend::from_shared(Arc::clone(&context)).ok();
            self.context = Some(context);
        }

        let context = self.context.as_ref()?;
        let backend = self.backend.as_ref()?;

        // 用后端声明的真实能力判断：图片已支持；径向渐变/非纯色文本或描边仍会降级
        if !scene_supported_with(&page.content, &backend.capabilities()) {
            return None;
        }

        let target = WgpuTarget::from_pixels(context, texture_width, texture_height, dpi).ok()?;
        backend
            .render_region(&page.content, &target, (0.0, 0.0))
            .ok()?;
        Some(target.texture().create_view(&wgpu::TextureViewDescriptor::default()))
    }

    /// wgpu 后端不支持的页面（图片/混合模式）回退到 vello_cpu，再上传成纹理。
    fn render_cpu(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        page: &Arc<Page>,
        dpi: f64,
    ) -> Option<wgpu::TextureView> {
        let mut cpu = CpuRasterizer::new();
        let image = cpu.rasterize_page(page, dpi).ok()?;

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("page.cpu"),
            size: wgpu::Extent3d {
                width: image.width,
                height: image.height,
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
                bytes_per_row: Some(image.width * 4),
                rows_per_image: Some(image.height),
            },
            wgpu::Extent3d {
                width: image.width,
                height: image.height,
                depth_or_array_layers: 1,
            },
        );

        Some(texture.create_view(&wgpu::TextureViewDescriptor::default()))
    }
}
