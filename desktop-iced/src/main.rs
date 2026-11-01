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

use std::collections::HashMap;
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
use ofdbox_reader_view::{
    CpuRasterizer, Rasterizer, TILE_PX, TileKey, TileView, ViewCore, dpi_bucket, page_device_size,
    tile_range, tile_size,
};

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
            page_index: app.page,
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
    page_index: usize,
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
            page_index: self.page_index,
            page_mm: self.page_mm,
            zoom: self.zoom,
            render_mode: self.render_mode,
        }
    }
}

#[derive(Debug)]
struct PagePrimitive {
    page: Arc<Page>,
    page_index: usize,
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
        pipeline.prepare_frame(
            device,
            queue,
            &self.page,
            self.page_index,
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
        pipeline.draw(encoder, target, clip_bounds);
    }
}

// ==================== tile pipeline ====================

/// Budget for cached tile textures (RGBA bytes + per-tile overhead).
const TILE_BUDGET_BYTES: usize = 96 * 1024 * 1024;

/// A tile texture and everything needed to draw it.
struct TileEntry {
    bind_group: wgpu::BindGroup,
    /// NDC rect of this tile: [left, top, right, bottom].
    uniform: wgpu::Buffer,
    bytes: usize,
    last_used: u64,
    /// Keeps the underlying texture alive (GPU backend target or CPU upload).
    _keepalive: TileKeepalive,
}

enum TileKeepalive {
    Gpu(WgpuTarget),
    Cpu(wgpu::Texture),
}

struct PagePipeline {
    blit: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    context: Option<Arc<WgpuContext>>,
    backend: Option<WgpuBackend>,
    tiles: HashMap<TileKey, TileEntry>,
    bytes: usize,
    frame: u64,
    /// Tiles to draw this frame, in draw order.
    draw_list: Vec<TileKey>,
    /// (page pointer, page index, DPI bucket, render mode) the cached tiles belong to.
    identity: Option<(usize, u32, u32, u8)>,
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
    fn prepare_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        page: &Arc<Page>,
        page_index: usize,
        page_mm: (f64, f64),
        zoom: f64,
        render_mode: RenderMode,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let (width_mm, height_mm) = page_mm;
        if !(width_mm > 0.0 && height_mm > 0.0) {
            self.draw_list.clear();
            return;
        }

        let scale_factor = viewport.scale_factor();
        let widget_width = (bounds.width * scale_factor).max(1.0);
        let widget_height = (bounds.height * scale_factor).max(1.0);

        // DPI at zoom 1 that fits the page, then quantized to a 16-DPI bucket for stability.
        // The display scale is computed separately, so quantization never shrinks the page on screen.
        let px_per_mm = (widget_width / width_mm as f32).min(widget_height / height_mm as f32);
        let display_width = width_mm as f32 * px_per_mm * zoom as f32;
        let base_fit = px_per_mm * 25.4 * zoom as f32;
        let base_dpi = (base_fit / 16.0).floor() * 16.0;
        let dpi_value = base_dpi.clamp(32.0, 400.0);
        let dpi_bucket_value = dpi_bucket(f64::from(dpi_value));
        let dpi = f64::from(dpi_bucket_value);

        let (page_width, page_height) = page_device_size(page_mm, dpi);
        if page_width == 0 || page_height == 0 {
            self.draw_list.clear();
            return;
        }

        // Screen pixels per texture pixel, and the centered page offset in screen pixels.
        let display_scale = display_width / page_width as f32;
        let offset_x = (widget_width - page_width as f32 * display_scale) * 0.5;
        let offset_y = (widget_height - page_height as f32 * display_scale) * 0.5;

        // Visible region in page device pixels (center-cropped when zoomed in).
        let visible_width = ((widget_width / display_scale).ceil() as u32).min(page_width);
        let visible_height = ((widget_height / display_scale).ceil() as u32).min(page_height);
        let x0 = (page_width - visible_width) / 2;
        let y0 = (page_height - visible_height) / 2;

        let Some((col0, col1, row0, row1)) = tile_range(
            (page_width, page_height),
            (x0, y0, x0 + visible_width, y0 + visible_height),
        ) else {
            self.draw_list.clear();
            return;
        };

        let identity = (
            Arc::as_ptr(page) as usize,
            page_index as u32,
            dpi_bucket_value,
            match render_mode {
                RenderMode::Gpu => 0,
                RenderMode::Cpu => 1,
            },
        );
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
        let mut draw_list = Vec::new();
        let mut rendered = 0usize;

        for row in row0..=row1 {
            for col in col0..=col1 {
                let key = TileKey::new(page_index, dpi_bucket_value, col, row);
                let size = tile_size((page_width, page_height), col, row);
                let origin = (col * TILE_PX, row * TILE_PX);

                if !self.tiles.contains_key(&key) {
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

                // NDC rect of the tile: [left, top, right, bottom].
                let left = (2.0 * (offset_x + origin.0 as f32 * display_scale) / widget_width) - 1.0;
                let right = (2.0
                    * (offset_x + (origin.0 + size.0) as f32 * display_scale)
                    / widget_width)
                    - 1.0;
                let top = 1.0
                    - (2.0 * (offset_y + origin.1 as f32 * display_scale) / widget_height);
                let bottom = 1.0
                    - (2.0
                        * (offset_y + (origin.1 + size.1) as f32 * display_scale)
                        / widget_height);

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
        }

        self.draw_list = draw_list;
        self.evict();

        if rendered > 0 {
            eprintln!(
                "tiles: rendered {rendered}, visible {}, cached {} ({:.1} MB), {:.0} ms, {dpi_bucket_value} DPI",
                self.draw_list.len(),
                self.tiles.len(),
                self.bytes as f64 / (1024.0 * 1024.0),
                started.elapsed().as_millis()
            );
        }
    }

    /// Render one tile with folio's wgpu backend (shared device, no readback).
    #[allow(clippy::too_many_arguments)]
    fn render_tile_gpu(
        &mut self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        page: &Arc<Page>,
        key: TileKey,
        size: (u32, u32),
        dpi: f64,
        origin: (u32, u32),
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
        if backend
            .render_region(
                &page.content,
                &target,
                (f64::from(origin.0), f64::from(origin.1)),
            )
            .is_err()
        {
            return false;
        }
        let view = target.texture().create_view(&wgpu::TextureViewDescriptor::default());
        self.insert_tile(device, key, size, view, TileKeepalive::Gpu(target))
    }

    /// Render one tile with vello_cpu, then upload it as a texture.
    #[allow(clippy::too_many_arguments)]
    fn render_tile_cpu(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        page: &Arc<Page>,
        key: TileKey,
        size: (u32, u32),
        dpi: f64,
        origin: (u32, u32),
    ) -> bool {
        let mut cpu = CpuRasterizer::new();
        let view = TileView {
            key,
            size_px: size,
            origin_px: (f64::from(origin.0), f64::from(origin.1)),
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

    /// Drop least-recently-used tiles that are not visible in this frame.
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
