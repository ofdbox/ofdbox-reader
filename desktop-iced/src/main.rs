//! desktop-iced: open a document + render pages with wgpu (shares iced's wgpu 27 device, zero-copy).
//!
//! Usage:
//! ```powershell
//! cargo run -p ofdbox-reader-desktop-iced            # pick a document with the "Open file" button
//! cargo run -p ofdbox-reader-desktop-iced -- <document path> [start page]
//! ```
//!
//! Render pipeline:
//! ```text
//! iced's wgpu 27 device/queue
//!   `- WgpuContext::from_device_queue        (shares the same GPU device as iced)
//!        `- WgpuBackend::render_region       (folio's wgpu compute backend)
//!             `- WgpuTarget texture        (page render result, Rgba8Unorm)
//!                  `- custom shader primitive  (samples it on a fullscreen quad into iced's target texture)
//! ```
//! No CPU readback anywhere in this path.
//!
//! Keyboard: Left/PageUp previous page, Right/PageDown/Space/Enter next page, +/- zoom, r reopen.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use iced::keyboard;
use iced::mouse;
use iced::widget::shader;
use iced::widget::shader::Viewport;
use iced::widget::{button, column, container, row, text, toggler, Space};
use iced::wgpu;
use iced::{Alignment, Element, Length, Rectangle, Subscription, Task};

use ofdbox_folio::ir::Page;
use ofdbox_folio::render::{WgpuBackend, WgpuContext, WgpuTarget};
use ofdbox_reader_view::raster::wgpu::scene_supported_with;
use ofdbox_reader_view::{CpuRasterizer, ViewCore, dpi_bucket, page_device_size};

const MIN_ZOOM: f64 = 0.5;
const MAX_ZOOM: f64 = 4.0;

/// Page render backend selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenderMode {
/// folio wgpu backend (shares iced's device); falls back to CPU when the backend cannot render the page.
    Gpu,
/// Force vello_cpu rendering.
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

    iced::application(
        move || {
            let mut app = App::new_empty(path.clone(), start_page);
// Document parsing happens on a background thread (see spawn_worker); the UI thread never blocks.
            app.open_async();
            app
        },
        update,
        view,
    )
    .title("OFDBox Reader · iced + wgpu（共享设备）")
    .window_size((1100.0, 820.0))
    .subscription(subscription)
    .run()
}

// ==================== App state ====================

// ==================== Background document thread ====================

/// Requests from the UI thread to the background document thread.
enum WorkerCommand {
    Open(PathBuf),
    LoadPage(usize),
}

/// Events from the background document thread to the UI.
#[derive(Debug, Clone)]
enum WorkerEvent {
    Opened(usize),
    Page {
        index: usize,
        page: Arc<Page>,
        size_mm: (f64, f64),
        elapsed_ms: u128,
    },
    Error(String),
}

/// Spawns a long-lived thread that owns `ViewCore`.
///
/// `ViewCore` holds a `DocumentSource` that is not `Send`, so it cannot be moved
/// across threads. All parsing (read file / open / parse page) happens here; the UI
/// thread only receives `Arc<Page>` and renders it.
fn spawn_worker(
    events: iced::futures::channel::mpsc::UnboundedSender<WorkerEvent>,
) -> std::sync::mpsc::Sender<WorkerCommand> {
    let (commands, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("ofdbox-document".to_owned())
        .spawn(move || {
            let mut core: Option<ViewCore> = None;
            while let Ok(command) = receiver.recv() {
                match command {
                    WorkerCommand::Open(path) => {
                        let result = std::fs::read(&path)
                            .map_err(|error| format!("failed to read: {error}"))
                            .and_then(|bytes| {
                                let mut opened = ViewCore::new();
                                opened
                                    .open_bytes(bytes)
                                    .map_err(|error| format!("failed to open: {error}"))
                                    .map(|count| (opened, count))
                            });
                        match result {
                            Ok((opened, count)) => {
                                core = Some(opened);
                                if events.unbounded_send(WorkerEvent::Opened(count)).is_err() {
                                    break;
                                }
                            }
                            Err(error) => {
                                let _ = events.unbounded_send(WorkerEvent::Error(error));
                            }
                        }
                    }
                    WorkerCommand::LoadPage(index) => {
                        let Some(core) = core.as_mut() else {
                            continue;
                        };
                        let started = Instant::now();
                        match core.page(index) {
                            Ok(page) => {
                                let size_mm = core
                                    .page_sizes()
                                    .get(index)
                                    .copied()
                                    .unwrap_or((210.0, 297.0));
                                let event = WorkerEvent::Page {
                                    index,
                                    page,
                                    size_mm,
                                    elapsed_ms: started.elapsed().as_millis(),
                                };
                                if events.unbounded_send(event).is_err() {
                                    break;
                                }
                            }
                            Err(error) => {
                                let _ = events.unbounded_send(WorkerEvent::Error(format!(
                                    "failed to load page: {error}"
                                )));
                            }
                        }
                    }
                }
            }
        })
        .expect("failed to spawn the document thread");
    commands
}

struct App {
    path: Option<PathBuf>,
    worker: std::sync::mpsc::Sender<WorkerCommand>,
    page: usize,
    page_count: usize,
    zoom: f64,
    render_mode: RenderMode,
    scene: Option<Arc<Page>>,
    scene_mm: (f64, f64),
    status: String,
}

/// Receiver of background-thread events. `Subscription::run` only accepts capture-free
/// function pointers, so the receiver lives in a static slot taken by the stream factory.
static WORKER_RECEIVER: std::sync::OnceLock<
    Mutex<Option<iced::futures::channel::mpsc::UnboundedReceiver<WorkerEvent>>>,
> = std::sync::OnceLock::new();

fn worker_event_stream() -> impl iced::futures::Stream<Item = Message> {
    let receiver = WORKER_RECEIVER.get().and_then(|slot| {
        slot.lock()
            .ok()
            .and_then(|mut slot| slot.take())
    });
    iced::futures::stream::unfold(receiver, |receiver| async move {
        let mut receiver = receiver?;
        use iced::futures::StreamExt as _;
        receiver
            .next()
            .await
            .map(|event| (Message::Worker(event), Some(receiver)))
    })
}

#[derive(Debug, Clone)]
enum Message {
    OpenFile,
    /// Events from the background document thread.
    Worker(WorkerEvent),
    PrevPage,
    NextPage,
    ZoomIn,
    ZoomOut,
    Reload,
    SetGpu(bool),
    Key(keyboard::Event),
}

fn file_name_of(path: &Option<PathBuf>) -> String {
    path.as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "未打开文档".to_owned())
}

impl App {
    fn new_empty(path: Option<PathBuf>, start_page: usize) -> Self {
        let (sender, receiver) = iced::futures::channel::mpsc::unbounded();
        let slot = WORKER_RECEIVER.get_or_init(|| Mutex::new(None));
        if let Ok(mut slot) = slot.lock() {
            *slot = Some(receiver);
        }
        let worker = spawn_worker(sender);
        Self {
            path,
            worker,
            page: start_page,
            page_count: 0,
            zoom: 1.0,
            render_mode: RenderMode::Gpu,
            scene: None,
            scene_mm: (0.0, 0.0),
            status: "正在启动…".into(),
        }
    }

    /// Ask the background thread to open the document (read + parse, non-blocking).
    fn open_async(&mut self) {
        let Some(path) = self.path.clone() else {
            self.status =
                "点击「打开文件」选择文档（支持 .ofd / .pdf / .docx；也可以拖入命令行参数）".into();
            return;
        };
        self.scene = None;
        self.page_count = 0;
        self.status = format!("正在打开 {}…", file_name_of(&self.path));
        let _ = self.worker.send(WorkerCommand::Open(path));
    }

    /// Ask the background thread to parse the current page (build Fixed IR), non-blocking.
    fn load_page_async(&mut self) {
        if self.page >= self.page_count {
            return;
        }
        self.status = format!(
            "{} · 正在加载第 {}/{} 页…",
            file_name_of(&self.path),
            self.page + 1,
            self.page_count
        );
        let _ = self.worker.send(WorkerCommand::LoadPage(self.page));
    }
}

fn update(app: &mut App, message: Message) -> Task<Message> {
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
                app.open_async();
            }
        }
        Message::Worker(event) => match event {
            WorkerEvent::Opened(count) => {
                app.page_count = count;
                if app.page >= count {
                    app.page = 0;
                }
                app.load_page_async();
            }
            WorkerEvent::Page {
                index,
                page,
                size_mm,
                elapsed_ms,
            } => {
                // A stale result from a previous page can arrive after a fast flip: drop it.
                if index != app.page {
                    return Task::none();
                }
                app.scene = Some(page);
                app.scene_mm = size_mm;
                app.status = format!(
                    "{} · 第 {}/{} 页 · {:.0}×{:.0} mm · 解析 {} ms",
                    file_name_of(&app.path),
                    index + 1,
                    app.page_count,
                    size_mm.0,
                    size_mm.1,
                    elapsed_ms
                );
            }
            WorkerEvent::Error(error) => app.status = error,
        },
        Message::PrevPage => {
            if app.page > 0 {
                app.page -= 1;
                app.load_page_async();
            }
        }
        Message::NextPage => {
            if app.page + 1 < app.page_count {
                app.page += 1;
                app.load_page_async();
            }
        }
        Message::ZoomIn => {
            app.zoom = (app.zoom * 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
        }
        Message::ZoomOut => {
            app.zoom = (app.zoom / 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
        }
        Message::Reload => {
            app.open_async();
        }
        Message::Key(event) => return handle_key(app, event),
    }
    Task::none()
}

fn handle_key(app: &mut App, event: keyboard::Event) -> Task<Message> {
    use keyboard::key::Named;
    if let keyboard::Event::KeyPressed { key, .. } = event {
        match key.as_ref() {
            keyboard::Key::Named(Named::ArrowLeft | Named::PageUp) => {
                return update(app, Message::PrevPage);
            }
            keyboard::Key::Named(
                Named::ArrowRight | Named::PageDown | Named::Space | Named::Enter,
            ) => return update(app, Message::NextPage),
            keyboard::Key::Character(character) if matches!(character, "+" | "=") => {
                return update(app, Message::ZoomIn);
            }
            keyboard::Key::Character(character) if character == "-" => {
                return update(app, Message::ZoomOut);
            }
            keyboard::Key::Character(character) if character == "r" => {
                return update(app, Message::Reload);
            }
            _ => {}
        }
    }
    Task::none()
}

fn subscription(_app: &App) -> Subscription<Message> {
    Subscription::batch([
        keyboard::listen().map(Message::Key),
        Subscription::run(worker_event_stream),
    ])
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

    let file_name = file_name_of(&app.path);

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

// ==================== iced custom shader primitive ====================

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

// ==================== wgpu pipeline ====================

#[derive(Clone, Copy, PartialEq, Eq)]
struct CacheKey {
    /// Page identity (`Arc::as_ptr`).
    page: usize,
    dpi: u32,
    width: u32,
    height: u32,
    /// 0 = GPU, 1 = CPU; used to re-render when the backend is switched.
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
    /// wgpu context shared with iced (wgpu 27).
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

        // Pick a DPI that fits the whole page into the widget, then apply the zoom factor.
        // Quantize to 16-DPI buckets so resizing the window does not re-render every frame.
        let fit_dpi = (widget_width * 25.4 / width_mm as f32)
            .min(widget_height * 25.4 / height_mm as f32)
            * zoom as f32;
        let quantized_dpi = (fit_dpi / 16.0).floor() * 16.0;
        let dpi = f64::from(quantized_dpi.clamp(32.0, 400.0));
        let (texture_width, texture_height) = page_device_size(page_mm, dpi);

        // 1:1 pixel mapping: texture pixels / widget physical pixels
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
            RenderMode::Gpu => "GPU (zero-copy)",
            RenderMode::Cpu => "CPU (manual)",
        };
        let view = match render_mode {
            RenderMode::Cpu => match self.render_cpu(device, queue, page, dpi) {
                Some(view) => view,
                None => {
                    eprintln!("CPU render failed");
                    return;
                }
            },
            RenderMode::Gpu => match self.render_gpu(device, queue, page, dpi, texture_width, texture_height) {
                Some(view) => view,
                None => {
                    backend_label = "CPU fallback";
                    match self.render_cpu(device, queue, page, dpi) {
                        Some(view) => view,
                        None => {
                            eprintln!("page render failed: neither wgpu nor CPU produced output");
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
            "render page: {backend_label} · {texture_width}×{texture_height} · {dpi:.0} DPI · {:.0} ms (no readback)",
            started.elapsed().as_millis()
        );
    }

    /// Render into a texture with folio's wgpu backend (shares iced's device/queue, no readback).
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

        // Check the real capabilities declared by the backend: images are supported; radial gradients
        // and non-solid text/stroke paints still degrade.
        if !scene_supported_with(&page.content, &backend.capabilities()) {
            return None;
        }

        let target = WgpuTarget::from_pixels(context, texture_width, texture_height, dpi).ok()?;
        backend
            .render_region(&page.content, &target, (0.0, 0.0))
            .ok()?;
        Some(target.texture().create_view(&wgpu::TextureViewDescriptor::default()))
    }

    /// Pages the wgpu backend cannot handle fall back to vello_cpu, then get uploaded as a texture.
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
