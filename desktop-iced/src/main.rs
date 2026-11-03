//! desktop-iced: OFDBox Reader on iced + wgpu 27.
//!
//! The document lives on a background thread (`worker`); the UI thread keeps only plain data
//! (page sizes, view parameters) and computes layout/tile placements locally (`plan`).
//! Tiles are rendered by folio's wgpu backend into textures shared with iced (`page_view`).

mod page_view;
mod plan;
mod worker;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use iced::futures::channel::mpsc::{Sender, UnboundedReceiver};
use iced::futures::{SinkExt, Stream, StreamExt};
use iced::keyboard;
use iced::mouse;
use iced::widget::shader;
use iced::widget::{
    Space, button, column, container, image, row, scrollable, stack, text, text_input, toggler,
};
use iced::window;
use iced::{Alignment, ContentFit, Element, Length, Size, Subscription, Task, Theme};

use ofdbox_folio::ir::{CompactLevel, Scene};
use ofdbox_reader_core::{AttachmentId, AttachmentInfo, OutlineItem, SearchHitInfo, TextPosition};
use ofdbox_reader_view::{
    DisplayMode, OverlayKind, PageOverlay, PreviewFitRequest, PreviewPriority, TILE_PX, TileKey,
    TileRequest, clamp_zoom, zoom_for_mode,
};

use page_view::{OverlayQuad, PageEvent, PagePoint, PageScene, PreviewImage, RenderMode};
use plan::{ViewParams, current_page, plan};
use worker::{SharedTarget, WorkerCommand, WorkerEvent};

const TOOLBAR_HEIGHT: f32 = 44.0;
const STATUS_HEIGHT: f32 = 28.0;
const SIDEBAR_WIDTH: f32 = 220.0;
const SCROLL_STEP: f64 = 48.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Thumbnails,
    Outline,
    Attachments,
    Search,
    Recent,
}

impl SidebarTab {
    fn label(self) -> &'static str {
        match self {
            Self::Thumbnails => "缩略图",
            Self::Outline => "大纲",
            Self::Attachments => "附件",
            Self::Search => "搜索",
            Self::Recent => "最近",
        }
    }
}

struct PasswordPrompt {
    input: String,
    message: String,
}

/// Last whole-page preview received from the pipeline service.
struct PreviewData {
    token: u64,
    page: usize,
    width: u32,
    height: u32,
    /// RGBA pixels when the CPU/RGBA pipeline path was used.
    rgba: Option<Arc<Vec<u8>>>,
    /// Texture rendered on iced's wgpu device (zero-copy path).
    target: Option<SharedTarget>,
    /// Page origin inside the target in device pixels (fit mode centers the page).
    origin_px: (f64, f64),
    /// Render DPI used inside the target.
    dpi: f64,
}

struct App {
    worker: std::sync::mpsc::Sender<WorkerCommand>,
    window_id: Option<window::Id>,
    window_size: (f32, f32),
    dpr: f32,

    path: Option<PathBuf>,
    doc_name: String,
    session: u64,
    page_sizes: Vec<(f64, f64)>,
    current: usize,
    zoom: f64,
    mode: DisplayMode,
    continuous: bool,
    scroll: (f64, f64),

    layout: Option<ofdbox_reader_view::DocumentLayout>,
    placements: Vec<ofdbox_reader_view::TilePlacement>,
    viewport_px: (u32, u32),
    dpi: u32,
    pages: HashMap<u32, Arc<Scene>>,
    render_mode: RenderMode,

    outline: Vec<OutlineItem>,
    attachments: Vec<AttachmentInfo>,
    thumbnails: HashMap<usize, image::Handle>,
    sidebar: Option<SidebarTab>,
    search_query: String,
    search_hits: Vec<SearchHitInfo>,
    search_overlays: Vec<PageOverlay>,
    selection_overlays: Vec<PageOverlay>,
    settings_open: bool,
    compact_level: CompactLevel,
    missing_fonts: bool,
    pending_fonts: bool,
    font_status: Option<String>,
    selection_anchor: Option<TextPosition>,
    selected_text: Option<String>,
    recent: Vec<PathBuf>,
    previews: HashMap<usize, PreviewData>,
    preview_generation: u64,
    preview_requested: Option<usize>,
    preview_only: bool,
    pipeline_tiles: bool,
    tile_targets: HashMap<TileKey, SharedTarget>,
    tile_inflight: std::collections::HashSet<TileKey>,
    tile_dpi: Option<u32>,
    tile_generation: u64,
    pending_search: Option<String>,
    pending_settings: bool,
    pending_tab: Option<SidebarTab>,

    password: Option<PasswordPrompt>,
    dark: bool,
    page_mm: Option<(f64, f64)>,
    last_parse_ms: Option<u128>,
    status: String,
}

static WORKER_RECEIVER: OnceLock<Mutex<Option<UnboundedReceiver<WorkerEvent>>>> = OnceLock::new();

fn worker_event_stream() -> impl Stream<Item = Message> {
    iced::stream::channel(8, |mut output: Sender<Message>| async move {
        let receiver = WORKER_RECEIVER
            .get()
            .and_then(|slot| slot.lock().ok().and_then(|mut slot| slot.take()));
        let Some(mut receiver) = receiver else {
            return;
        };
        while let Some(event) = receiver.next().await {
            if output.send(Message::Worker(event)).await.is_err() {
                break;
            }
        }
    })
}

#[derive(Debug, Clone)]
enum Message {
    OpenFile,
    OpenFileFrom(PathBuf),
    Worker(WorkerEvent),
    PrevPage,
    NextPage,
    GoToPage(usize),
    SetMode(DisplayMode),
    ZoomIn,
    ZoomOut,
    ToggleContinuous(bool),
    ToggleTheme,
    ToggleRenderMode,
    ToggleSettings,
    SetCompactLevel(CompactLevel),
    LoadFonts,
    FontIgnore,
    ToggleSidebar(SidebarTab),
    SearchChanged(String),
    SearchSubmit,
    Scroll(mouse::ScrollDelta),
    Resize(Size),
    WindowFound(Option<window::Id>),
    ScaleFactor(f32),
    PasswordInput(String),
    PasswordSubmit,
    PasswordCancel,
    SaveAttachment(AttachmentId),
    OpenAttachment(AttachmentId),
    ClearRecent,
    Page(PageEvent),
    CopySelection,
    CloseSelection,
    Key(keyboard::Event),
}

impl From<PageEvent> for Message {
    fn from(event: PageEvent) -> Self {
        Self::Page(event)
    }
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let (sender, receiver) = iced::futures::channel::mpsc::unbounded();
        let worker = worker::spawn(sender);
        let _ = WORKER_RECEIVER.set(Mutex::new(Some(receiver)));

        let mut app = Self {
            worker,
            window_id: None,
            window_size: (1200.0, 860.0),
            dpr: 1.0,
            path: None,
            doc_name: String::new(),
            session: 0,
            page_sizes: Vec::new(),
            current: 0,
            zoom: 1.0,
            mode: DisplayMode::FitWidth,
            continuous: false,
            scroll: (0.0, 0.0),
            layout: None,
            placements: Vec::new(),
            viewport_px: (1, 1),
            dpi: 96,
            pages: HashMap::new(),
            render_mode: RenderMode::Gpu,
            outline: Vec::new(),
            attachments: Vec::new(),
            thumbnails: HashMap::new(),
            sidebar: None,
            search_query: String::new(),
            search_hits: Vec::new(),
            search_overlays: Vec::new(),
            selection_overlays: Vec::new(),
            settings_open: false,
            compact_level: CompactLevel::Safe,
            missing_fonts: false,
            pending_fonts: false,
            font_status: None,
            selection_anchor: None,
            selected_text: None,
            recent: load_recent(),
            previews: HashMap::new(),
            preview_generation: 0,
            preview_requested: None,
            preview_only: false,
            pipeline_tiles: false,
            tile_targets: HashMap::new(),
            tile_inflight: std::collections::HashSet::new(),
            tile_dpi: None,
            tile_generation: 0,
            pending_search: None,
            pending_settings: false,
            pending_tab: None,
            password: None,
            dark: true,
            page_mm: None,
            last_parse_ms: None,
            status: "打开一个文档开始".to_owned(),
        };

        // Usage: [path] [--search QUERY] [--settings] [--tab thumbnails|outline|attachments|search]
        let mut path_arg: Option<PathBuf> = None;
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut index = 0;
        while index < args.len() {
            match args[index].as_str() {
                "--search" => {
                    app.pending_search = args.get(index + 1).cloned();
                    index += 2;
                }
                "--settings" => {
                    app.pending_settings = true;
                    index += 1;
                }
                "--fonts" => {
                    app.pending_fonts = true;
                    index += 1;
                }
                "--preview-only" => {
                    app.preview_only = true;
                    index += 1;
                }
                "--pipeline-tiles" => {
                    app.pipeline_tiles = true;
                    index += 1;
                }
                "--tab" => {
                    app.pending_tab = args.get(index + 1).and_then(|name| match name.as_str() {
                        "thumbnails" => Some(SidebarTab::Thumbnails),
                        "outline" => Some(SidebarTab::Outline),
                        "attachments" => Some(SidebarTab::Attachments),
                        "search" => Some(SidebarTab::Search),
                        "recent" => Some(SidebarTab::Recent),
                        _ => None,
                    });
                    index += 2;
                }
                other if !other.starts_with("--") => {
                    if path_arg.is_none() {
                        path_arg = Some(PathBuf::from(other));
                    }
                    index += 1;
                }
                _ => index += 1,
            }
        }

        if let Some(path) = path_arg {
            app.doc_name = file_name(&path);
            app.path = Some(path.clone());
            let _ = app.worker.send(WorkerCommand::Open {
                path,
                password: None,
            });
            app.status = "正在打开文档…".to_owned();
        }

        if let Some(tab) = app.pending_tab.take() {
            app.sidebar = Some(tab);
            if tab == SidebarTab::Thumbnails {
                app.request_thumbnails();
            }
        }

        (app, window::latest().map(Message::WindowFound))
    }

    fn viewport_css(&self) -> (f64, f64) {
        let sidebar = if self.sidebar.is_some() {
            SIDEBAR_WIDTH
        } else {
            0.0
        };
        (
            f64::from((self.window_size.0 - sidebar).max(120.0)),
            f64::from((self.window_size.1 - TOOLBAR_HEIGHT - STATUS_HEIGHT).max(120.0)),
        )
    }

    fn params(&self) -> ViewParams {
        ViewParams {
            page_sizes: self.page_sizes.clone(),
            current: self.current,
            zoom: self.zoom,
            mode: self.mode,
            continuous: self.continuous,
            scroll: self.scroll,
            viewport_css: self.viewport_css(),
            dpr: self.dpr,
        }
    }

    fn effective_zoom(&self) -> f64 {
        if self.mode.is_fit() {
            clamp_zoom(zoom_for_mode(
                self.mode,
                self.viewport_css(),
                &self.page_sizes,
                self.current,
                self.zoom,
            ))
        } else {
            clamp_zoom(self.zoom)
        }
    }

    fn refresh_plan(&mut self) {
        if self.page_sizes.is_empty() {
            self.placements.clear();
            self.layout = None;
            return;
        }
        let params = self.params();
        if self.mode.is_fit() {
            self.zoom = params.effective_zoom();
        }
        let Some(computed) = plan(&params) else {
            self.placements.clear();
            return;
        };
        self.scroll = computed
            .layout
            .clamp_scroll(self.scroll, params.viewport_css);
        self.viewport_px = computed.viewport_px;
        self.dpi = computed.dpi;
        self.placements = computed.placements;
        if self.continuous {
            self.current = current_page(&computed.layout, self.scroll, self.viewport_css());
        }
        self.layout = Some(computed.layout);
        self.page_mm = self.page_sizes.get(self.current).copied();

        self.request_pipeline_tiles();

        if !self.previews.contains_key(&self.current)
            && self.preview_requested != Some(self.current)
        {
            self.preview_requested = Some(self.current);
            self.request_preview_for(self.current, PreviewPriority::High, true);
        }

        let mut requested = std::collections::HashSet::new();
        for placement in &self.placements {
            let page = placement.key.page;
            if !self.pages.contains_key(&page) && requested.insert(page) {
                let _ = self.worker.send(WorkerCommand::LoadPage(page as usize));
            }
        }
    }

    fn apply_zoom(&mut self, requested: f64) {
        let old = self.effective_zoom();
        let new = clamp_zoom(requested);
        let (width, height) = self.viewport_css();
        let center = (self.scroll.0 + width * 0.5, self.scroll.1 + height * 0.5);
        let ratio = new / old.max(0.01);
        self.mode = DisplayMode::Custom;
        self.zoom = new;
        self.scroll = (
            (center.0 * ratio - width * 0.5).max(0.0),
            (center.1 * ratio - height * 0.5).max(0.0),
        );
        self.refresh_plan();
    }

    fn set_mode(&mut self, mode: DisplayMode) {
        self.mode = mode;
        if mode.is_fit() {
            self.zoom = zoom_for_mode(
                mode,
                self.viewport_css(),
                &self.page_sizes,
                self.current,
                self.zoom,
            );
        }
        self.scroll = (0.0, 0.0);
        self.refresh_plan();
    }

    fn step(&mut self, delta: i32) {
        if self.page_sizes.is_empty() {
            return;
        }
        if self.continuous {
            let dy = f64::from(delta) * self.viewport_css().1 * 0.9;
            self.scroll.1 = (self.scroll.1 + dy).max(0.0);
            self.refresh_plan();
        } else {
            let last = self.page_sizes.len().saturating_sub(1);
            let next = if delta < 0 {
                self.current.saturating_sub(delta.unsigned_abs() as usize)
            } else {
                self.current.saturating_add(delta as usize).min(last)
            };
            self.go_to_page(next);
        }
    }

    fn go_to_page(&mut self, page: usize) {
        if self.page_sizes.is_empty() {
            return;
        }
        self.current = page.min(self.page_sizes.len() - 1);
        if self.continuous {
            self.refresh_plan();
            if let Some(layout) = self.layout.as_ref()
                && let Some(slot) = layout.slots.iter().find(|slot| slot.page == self.current)
            {
                self.scroll.1 = slot.top_px;
            }
        } else {
            self.scroll = (0.0, 0.0);
        }
        self.refresh_plan();
    }

    fn scroll_by(&mut self, dy: f64) {
        self.scroll.1 += dy;
        self.refresh_plan();
    }

    fn request_thumbnails(&mut self) {
        let limit = self.page_sizes.len().min(64);
        for page in 0..limit {
            if !self.thumbnails.contains_key(&page) {
                let _ = self.worker.send(WorkerCommand::LoadThumbnail {
                    page,
                    max_dimension: 200,
                });
            }
        }
    }

    fn open_path(&mut self, path: PathBuf) {
        self.doc_name = file_name(&path);
        self.path = Some(path.clone());
        self.status = format!("正在打开 {}…", self.doc_name);
        let _ = self.worker.send(WorkerCommand::Open {
            path,
            password: None,
        });
    }

    fn when_opened(&mut self, count: usize, page_sizes: Vec<(f64, f64)>, missing_fonts: bool) {
        self.session += 1;
        self.page_sizes = if page_sizes.is_empty() {
            vec![(210.0, 297.0); count]
        } else {
            page_sizes
        };
        self.current = 0;
        self.scroll = (0.0, 0.0);
        self.pages.clear();
        self.thumbnails.clear();
        self.previews.clear();
        self.preview_requested = None;
        self.tile_targets.clear();
        self.tile_inflight.clear();
        self.tile_dpi = None;
        self.tile_generation = self.tile_generation.wrapping_add(1);
        self.outline.clear();
        self.attachments.clear();
        self.search_hits.clear();
        self.search_overlays.clear();
        self.selection_overlays.clear();
        self.selection_anchor = None;
        self.selected_text = None;
        self.missing_fonts = missing_fonts || self.pending_fonts;
        self.pending_fonts = false;
        self.font_status = None;
        self.mode = DisplayMode::FitWidth;
        if let Some(path) = self.path.clone() {
            note_recent(&mut self.recent, path);
        }
        self.status = format!("{} · {} 页", self.doc_name, count);
        self.refresh_plan();
        let _ = self.worker.send(WorkerCommand::LoadPage(0));
        let _ = self.worker.send(WorkerCommand::LoadOutline);
        let _ = self.worker.send(WorkerCommand::LoadAttachments);
        if let Some(tab) = self.pending_tab.take() {
            self.sidebar = Some(tab);
        }
        if self.sidebar == Some(SidebarTab::Thumbnails) {
            self.request_thumbnails();
        }
        if let Some(query) = self.pending_search.take() {
            self.search_query = query.clone();
            let _ = self.worker.send(WorkerCommand::Search(query));
        }
        if self.pending_settings {
            self.pending_settings = false;
            self.settings_open = true;
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::OpenFileFrom(path) => {
                self.open_path(path);
            }
            Message::OpenFile => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("文档", &["ofd", "pdf", "docx", "md"])
                    .add_filter("所有文件", &["*"])
                    .pick_file()
                {
                    self.open_path(path);
                }
            }
            Message::Worker(event) => match event {
                WorkerEvent::Opened {
                    count,
                    page_sizes,
                    missing_fonts,
                } => {
                    self.when_opened(count, page_sizes, missing_fonts);
                }
                WorkerEvent::Page {
                    index,
                    scene,
                    elapsed_ms,
                } => {
                    self.pages.insert(index as u32, scene);
                    self.last_parse_ms = Some(elapsed_ms);
                    self.refresh_plan();
                }
                WorkerEvent::Outline(outline) => self.outline = outline,
                WorkerEvent::Attachments(attachments) => self.attachments = attachments,
                WorkerEvent::Thumbnail {
                    page,
                    width,
                    height,
                    rgba,
                } => {
                    self.thumbnails
                        .insert(page, image::Handle::from_rgba(width, height, rgba));
                }
                WorkerEvent::Search { hits, highlights } => {
                    self.search_hits = hits;
                    self.search_overlays = highlights;
                    self.sidebar = Some(SidebarTab::Search);
                    let total: usize = self
                        .search_overlays
                        .iter()
                        .map(|overlay| overlay.rects.len())
                        .sum();
                    self.status =
                        format!("搜索命中 {total} 处 / {} 页", self.search_overlays.len());
                }
                WorkerEvent::Hit { position } => {
                    if position.is_some() {
                        self.selection_anchor = position;
                    }
                }
                WorkerEvent::Selection { text, overlays } => {
                    self.selection_overlays = overlays;
                    let text = normalize_selection(&text);
                    if text.is_empty() {
                        self.selected_text = None;
                    } else {
                        self.status = format!("已选择 {} 个字符", text.chars().count());
                        self.selected_text = Some(text);
                    }
                }
                WorkerEvent::PreviewFrame {
                    request,
                    generation,
                    page,
                    width,
                    height,
                    rgba,
                } => {
                    if generation == self.preview_generation {
                        self.store_preview(
                            page,
                            PreviewData {
                                token: request,
                                page,
                                width,
                                height,
                                rgba: Some(Arc::new(rgba)),
                                target: None,
                                origin_px: (0.0, 0.0),
                                dpi: 0.0,
                            },
                        );
                    }
                }
                WorkerEvent::PreviewTarget {
                    request,
                    generation,
                    page,
                    width,
                    height,
                    origin_px,
                    dpi,
                    target,
                } => {
                    if generation == self.preview_generation {
                        self.store_preview(
                            page,
                            PreviewData {
                                token: request,
                                page,
                                width,
                                height,
                                rgba: None,
                                target: Some(target),
                                origin_px,
                                dpi,
                            },
                        );
                    }
                }
                WorkerEvent::TileTarget {
                    key,
                    width: _width,
                    height: _height,
                    dpi: _dpi,
                    origin_px: _origin,
                    target,
                } => {
                    self.tile_inflight.remove(&key);
                    self.tile_targets.insert(key, target);
                }
                WorkerEvent::TileFailed { key, message } => {
                    self.tile_inflight.remove(&key);
                    log::warn!("pipeline tile {key:?} failed: {message}");
                    self.status = format!("管线 tile 渲染失败，回退直连渲染：{message}");
                    self.pipeline_tiles = false;
                    self.tile_targets.clear();
                }
                WorkerEvent::PreviewError { request, message } => {
                    if request != 0 {
                        log::warn!("preview request {request} failed: {message}");
                    }
                    self.status = format!("预览失败：{message}");
                }
                WorkerEvent::PreviewQueueFull => {
                    self.status = "预览队列已满，仅渲染可见区域".to_owned();
                }
                WorkerEvent::Invalidated => {
                    self.pages.clear();
                    self.thumbnails.clear();
                    self.session += 1;
                    self.missing_fonts = false;
                    self.font_status = None;
                    self.status = "已重新加载".to_owned();
                    self.refresh_plan();
                }
                WorkerEvent::PasswordRequired => {
                    self.password = Some(PasswordPrompt {
                        input: String::new(),
                        message: "此文档已加密，请输入密码".to_owned(),
                    });
                    self.status = "需要密码".to_owned();
                }
                WorkerEvent::PasswordIncorrect => {
                    if let Some(prompt) = self.password.as_mut() {
                        prompt.message = "密码错误，请重试".to_owned();
                    }
                    self.status = "密码错误".to_owned();
                }
                WorkerEvent::AttachmentSaved { name, path } => {
                    self.status = format!("已保存 {name} → {}", path.display());
                }
                WorkerEvent::AttachmentOpened { name } => {
                    self.status = format!("正在打开附件 {name}");
                }
                WorkerEvent::Error(error) => self.status = error,
            },
            Message::PrevPage => self.step(-1),
            Message::NextPage => self.step(1),
            Message::GoToPage(page) => self.go_to_page(page),
            Message::SetMode(mode) => self.set_mode(mode),
            Message::ZoomIn => self.apply_zoom(self.effective_zoom() * 1.25),
            Message::ZoomOut => self.apply_zoom(self.effective_zoom() / 1.25),
            Message::ToggleContinuous(continuous) => {
                self.continuous = continuous;
                self.scroll = (0.0, 0.0);
                self.refresh_plan();
            }
            Message::ToggleTheme => self.dark = !self.dark,
            Message::ToggleRenderMode => {
                self.render_mode = match self.render_mode {
                    RenderMode::Gpu => RenderMode::Cpu,
                    RenderMode::Cpu => RenderMode::Gpu,
                };
                self.status = format!("{} 渲染", self.render_mode.label());
            }
            Message::ToggleSettings => self.settings_open = !self.settings_open,
            Message::SetCompactLevel(level) => {
                self.compact_level = level;
                self.settings_open = false;
                self.pages.clear();
                self.session += 1;
                let _ = self.worker.send(WorkerCommand::SetCompactLevel(level));
                self.status = format!("压缩级别：{}", compact_label(level));
            }
            Message::LoadFonts => {
                if let Some(paths) = rfd::FileDialog::new()
                    .add_filter("字体", &["ttf", "otf", "ttc"])
                    .pick_files()
                {
                    let mut fonts = Vec::new();
                    for path in paths {
                        if let Ok(bytes) = std::fs::read(&path) {
                            let name = path
                                .file_stem()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.display().to_string());
                            fonts.push((name, bytes));
                        }
                    }
                    if !fonts.is_empty() {
                        let _ = self.worker.send(WorkerCommand::LoadFonts(fonts));
                        self.font_status = Some("正在加载字体…".to_owned());
                    }
                }
            }
            Message::FontIgnore => {
                self.missing_fonts = false;
                self.font_status = None;
            }
            Message::ToggleSidebar(tab) => {
                self.sidebar = if self.sidebar == Some(tab) {
                    None
                } else {
                    Some(tab)
                };
                if self.sidebar == Some(SidebarTab::Thumbnails) {
                    self.request_thumbnails();
                }
                self.refresh_plan();
            }
            Message::SearchChanged(query) => self.search_query = query,
            Message::SearchSubmit => {
                if !self.search_query.trim().is_empty() {
                    let _ = self
                        .worker
                        .send(WorkerCommand::Search(self.search_query.clone()));
                    self.status = format!("搜索「{}」…", self.search_query);
                }
            }
            Message::Scroll(delta) => {
                let dy = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => y,
                    mouse::ScrollDelta::Pixels { y, .. } => y / 40.0,
                };
                // Wheel deltas are negative when scrolling down.
                self.scroll_by(-f64::from(dy) * SCROLL_STEP);
            }
            Message::Resize(size) => {
                self.window_size = (size.width, size.height);
                self.refresh_plan();
            }
            Message::WindowFound(id) => {
                self.window_id = id;
                if let Some(id) = id {
                    return window::scale_factor(id).map(Message::ScaleFactor);
                }
            }
            Message::ScaleFactor(factor) => {
                self.dpr = factor.max(0.5);
                self.refresh_plan();
            }
            Message::PasswordInput(input) => {
                if let Some(prompt) = self.password.as_mut() {
                    prompt.input = input;
                }
            }
            Message::PasswordSubmit => {
                if let Some(input) = self.password.as_ref().map(|prompt| prompt.input.clone())
                    && let Some(path) = self.path.clone()
                {
                    let _ = self.worker.send(WorkerCommand::Open {
                        path,
                        password: Some(input),
                    });
                    self.status = "正在校验密码…".to_owned();
                }
            }
            Message::PasswordCancel => {
                self.password = None;
                self.status = "已取消".to_owned();
            }
            Message::OpenAttachment(id) => {
                let _ = self.worker.send(WorkerCommand::OpenAttachment { id });
            }
            Message::ClearRecent => {
                self.recent.clear();
                save_recent(&self.recent);
            }
            Message::SaveAttachment(id) => {
                let name = self
                    .attachments
                    .iter()
                    .find(|attachment| attachment.id == id)
                    .map(|attachment| attachment.name.clone())
                    .unwrap_or_else(|| "attachment.bin".to_owned());
                if let Some(path) = rfd::FileDialog::new().set_file_name(&name).save_file() {
                    let _ = self.worker.send(WorkerCommand::SaveAttachment { id, path });
                }
            }
            Message::Page(event) => match event {
                PageEvent::Press(point) => {
                    self.selection_anchor = None;
                    self.selected_text = None;
                    self.selection_overlays.clear();
                    self.request_hit(point);
                }
                PageEvent::Move(point) => {
                    if self.selection_anchor.is_some() {
                        self.request_selection(point);
                    }
                }
                PageEvent::Release(point) => {
                    if self.selection_anchor.is_some() {
                        self.request_selection(point);
                    }
                }
            },
            Message::CopySelection => {
                if let Some(text) = self.selected_text.clone() {
                    self.status = format!("已复制 {} 个字符", text.chars().count());
                    return iced::clipboard::write::<Message>(text);
                }
            }
            Message::CloseSelection => {
                self.selection_anchor = None;
                self.selected_text = None;
                self.selection_overlays.clear();
            }
            Message::Key(event) => {
                if let keyboard::Event::KeyPressed { key, modifiers, .. } = &event {
                    if modifiers.control()
                        && matches!(key.as_ref(), keyboard::Key::Character("c" | "C"))
                    {
                        return self.update(Message::CopySelection);
                    }
                    if let Some(message) = key_message(key.as_ref(), self) {
                        return self.update(message);
                    }
                }
            }
        }
        Task::none()
    }

    fn theme(&self) -> Theme {
        if self.dark { Theme::Dark } else { Theme::Light }
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            Subscription::run(worker_event_stream),
            keyboard::listen().map(Message::Key),
            iced::event::listen_with(|event, _status, _window| match event {
                iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                    Some(Message::Scroll(delta))
                }
                _ => None,
            }),
            window::resize_events().map(|(_, size)| Message::Resize(size)),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        let toolbar = self.toolbar();
        let body: Element<'_, Message> = if self.sidebar.is_some() {
            row![self.sidebar(), self.page_area()]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            self.page_area()
        };
        let status = self.status_bar();
        let base = column![toolbar, body, status]
            .width(Length::Fill)
            .height(Length::Fill);

        let mut content: Element<'_, Message> = base.into();
        if self.selected_text.is_some() {
            content = stack![content, self.selection_card()].into();
        }
        if self.password.is_some() {
            content = stack![content, self.password_overlay()].into();
        } else if self.settings_open {
            content = stack![content, self.settings_overlay()].into();
        } else if self.missing_fonts {
            content = stack![content, self.font_overlay()].into();
        }
        content
    }

    fn toolbar(&self) -> Element<'_, Message> {
        let count = self.page_sizes.len();
        let page_label = if count == 0 {
            "0 / 0".to_owned()
        } else {
            format!("{} / {}", self.current + 1, count)
        };

        let mut modes = row![].spacing(4);
        for (mode, label) in [
            (DisplayMode::ActualSize, "1:1"),
            (DisplayMode::FitWidth, "适宽"),
            (DisplayMode::FitHeight, "适高"),
            (DisplayMode::FitPage, "整页"),
        ] {
            let active = self.mode == mode;
            modes = modes.push(
                button(text(label))
                    .padding([4, 8])
                    .style(if active {
                        button::primary
                    } else {
                        button::secondary
                    })
                    .on_press(Message::SetMode(mode)),
            );
        }

        let mut side = row![].spacing(2);
        for tab in [
            SidebarTab::Thumbnails,
            SidebarTab::Outline,
            SidebarTab::Attachments,
            SidebarTab::Search,
            SidebarTab::Recent,
        ] {
            let active = self.sidebar == Some(tab);
            side = side.push(
                button(text(tab.label()))
                    .padding([4, 6])
                    .style(if active {
                        button::primary
                    } else {
                        button::secondary
                    })
                    .on_press(Message::ToggleSidebar(tab)),
            );
        }

        container(
            row![
                button("打开").on_press(Message::OpenFile),
                button("上一页").on_press(Message::PrevPage),
                text(page_label).width(Length::Fixed(64.0)),
                button("下一页").on_press(Message::NextPage),
                Space::new().width(Length::Fixed(6.0)),
                modes,
                Space::new().width(Length::Fixed(6.0)),
                button("−").on_press(Message::ZoomOut),
                text(format!("{:.0}%", self.effective_zoom() * 100.0)).width(Length::Fixed(52.0)),
                button("+").on_press(Message::ZoomIn),
                Space::new().width(Length::Fixed(6.0)),
                toggler(self.continuous).on_toggle(Message::ToggleContinuous),
                Space::new().width(Length::Fixed(6.0)),
                side,
                Space::new().width(Length::Fill),
                button(text(format!("{} 渲染", self.render_mode.label())))
                    .padding([4, 6])
                    .on_press(Message::ToggleRenderMode),
                button("设置")
                    .padding([4, 6])
                    .on_press(Message::ToggleSettings),
                toggler(self.dark).on_toggle(|_| Message::ToggleTheme),
            ]
            .spacing(4)
            .align_y(Alignment::Center)
            .padding([6, 8]),
        )
        .width(Length::Fill)
        .height(Length::Fixed(TOOLBAR_HEIGHT))
        .style(container::bordered_box)
        .into()
    }

    fn page_area(&self) -> Element<'_, Message> {
        let preview = self.preview_image();
        let placements = if self.preview_only {
            Vec::new()
        } else {
            self.placements.clone()
        };
        if placements.is_empty() && preview.is_none() {
            let placeholder = container(
                text(if self.page_sizes.is_empty() {
                    "打开一个文档开始"
                } else {
                    "正在渲染…"
                })
                .size(18),
            )
            .center(Length::Fill)
            .width(Length::Fill)
            .height(Length::Fill);
            // Render a tiny shader even before any page exists: creating the primitive publishes
            // the shared wgpu context (iced's device) for the preview pipeline and warms up the
            // shader modules.
            let warmup = shader(PageScene {
                placements: Vec::new(),
                viewport_px: self.viewport_px,
                pages: HashMap::new(),
                tile_targets: HashMap::new(),
                pipeline_tiles: false,
                overlays: Vec::new(),
                preview: None,
                dpr: self.dpr,
                session: self.session,
                render_mode: self.render_mode,
            })
            .width(Length::Fixed(1.0))
            .height(Length::Fixed(1.0));
            return stack![placeholder, warmup].into();
        }

        shader(PageScene {
            placements,
            viewport_px: self.viewport_px,
            pages: self.pages.clone(),
            tile_targets: if self.pipeline_tiles {
                self.tile_targets
                    .iter()
                    .map(|(key, target)| (*key, Arc::clone(&target.0)))
                    .collect()
            } else {
                HashMap::new()
            },
            pipeline_tiles: self.pipeline_tiles,
            overlays: self.overlay_quads(),
            preview,
            dpr: self.dpr,
            session: self.session,
            render_mode: self.render_mode,
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn sidebar(&self) -> Element<'_, Message> {
        let tab = self.sidebar.unwrap_or(SidebarTab::Thumbnails);
        let content: Element<'_, Message> = match tab {
            SidebarTab::Thumbnails => self.thumbnails_panel(),
            SidebarTab::Outline => self.outline_panel(),
            SidebarTab::Attachments => self.attachments_panel(),
            SidebarTab::Search => self.search_panel(),
            SidebarTab::Recent => self.recent_panel(),
        };
        container(
            column![text(tab.label()).size(15), content]
                .spacing(8)
                .padding(8),
        )
        .width(Length::Fixed(SIDEBAR_WIDTH))
        .height(Length::Fill)
        .style(container::bordered_box)
        .into()
    }

    fn thumbnails_panel(&self) -> Element<'_, Message> {
        let mut list = column![].spacing(8);
        for page in 0..self.page_sizes.len().min(64) {
            let label = text(format!("第 {} 页", page + 1)).size(12);
            let preview: Element<'_, Message> = match self.thumbnails.get(&page) {
                Some(handle) => image(handle.clone())
                    .width(Length::Fixed(120.0))
                    .content_fit(ContentFit::Contain)
                    .into(),
                None => text("…").size(12).into(),
            };
            let mut entry = button(
                column![preview, label]
                    .spacing(4)
                    .align_x(Alignment::Center),
            )
            .padding(4)
            .width(Length::Fill);
            if page != self.current {
                entry = entry.style(button::secondary);
            }
            list = list.push(entry.on_press(Message::GoToPage(page)));
        }
        if self.thumbnails.len() < self.page_sizes.len() {
            list = list.push(text("正在生成缩略图…").size(11));
        }
        scrollable(list).height(Length::Fill).into()
    }

    fn outline_panel(&self) -> Element<'_, Message> {
        if self.outline.is_empty() {
            return text("无大纲").size(12).into();
        }
        let mut flattened = Vec::new();
        flatten_outline(&self.outline, 0, &mut flattened);
        let mut list = column![].spacing(2);
        for (depth, title, page) in flattened {
            list = list.push(
                button(text(format!("{}{}", "    ".repeat(depth), title)).size(13))
                    .padding([2, 6])
                    .width(Length::Fill)
                    .style(button::text)
                    .on_press(Message::GoToPage(page)),
            );
        }
        scrollable(list).height(Length::Fill).into()
    }

    fn attachments_panel(&self) -> Element<'_, Message> {
        if self.attachments.is_empty() {
            return text("无附件").size(12).into();
        }
        let mut list = column![].spacing(6);
        for attachment in &self.attachments {
            list = list.push(
                row![
                    text(attachment.name.clone()).size(12).width(Length::Fill),
                    button("打开")
                        .padding([2, 6])
                        .on_press(Message::OpenAttachment(attachment.id)),
                    button("保存")
                        .padding([2, 6])
                        .on_press(Message::SaveAttachment(attachment.id)),
                ]
                .align_y(Alignment::Center),
            );
        }
        scrollable(list).height(Length::Fill).into()
    }

    fn recent_panel(&self) -> Element<'_, Message> {
        if self.recent.is_empty() {
            return text("还没有打开过文档").size(12).into();
        }
        let mut list = column![].spacing(2);
        for path in &self.recent {
            list = list.push(
                button(text(file_name(path)).size(12))
                    .padding([2, 6])
                    .width(Length::Fill)
                    .style(button::text)
                    .on_press(Message::OpenFileFrom(path.clone())),
            );
        }
        list = list.push(
            button("清空最近")
                .padding([2, 6])
                .on_press(Message::ClearRecent),
        );
        scrollable(list).height(Length::Fill).into()
    }

    fn search_panel(&self) -> Element<'_, Message> {
        let input = text_input("关键字…", &self.search_query)
            .on_input(Message::SearchChanged)
            .on_submit(Message::SearchSubmit);
        if self.search_hits.is_empty() {
            return column![
                input,
                text(if self.search_query.is_empty() {
                    "输入关键字后回车"
                } else {
                    "无结果"
                })
                .size(12),
            ]
            .spacing(6)
            .into();
        }
        let mut list = column![input].spacing(6);
        for hit in &self.search_hits {
            list = list.push(
                button(text(format!("第 {} 页", hit.page + 1)).size(13))
                    .padding([2, 6])
                    .width(Length::Fill)
                    .style(button::text)
                    .on_press(Message::GoToPage(hit.page)),
            );
        }
        scrollable(list).height(Length::Fill).into()
    }

    fn status_bar(&self) -> Element<'_, Message> {
        let mut parts = vec![self.doc_name.clone()];
        if !self.page_sizes.is_empty() {
            parts.push(format!(
                "第 {} / {} 页",
                self.current + 1,
                self.page_sizes.len()
            ));
        }
        parts.push(format!("{:.0}%", self.effective_zoom() * 100.0));
        parts.push(self.mode.label().to_owned());
        if let Some((width, height)) = self.page_mm {
            parts.push(format!("{width:.0}\u{00d7}{height:.0} mm"));
        }
        parts.push(format!("{} DPI", self.dpi));
        parts.push(format!("{} 渲染", self.render_mode.label()));
        parts.push(format!("压缩 {}", compact_label(self.compact_level)));
        if let Some(ms) = self.last_parse_ms {
            parts.push(format!("解析 {ms} ms"));
        }
        if let Some(text) = self.selected_text.as_ref() {
            parts.push(format!("已选 {} 字", text.chars().count()));
        }
        parts.push(self.status.clone());
        container(text(parts.join("  ·  ")).size(12))
            .width(Length::Fill)
            .height(Length::Fixed(STATUS_HEIGHT))
            .padding([4, 8])
            .style(container::bordered_box)
            .into()
    }

    fn request_preview_for(
        &mut self,
        page: usize,
        priority: PreviewPriority,
        bump_generation: bool,
    ) {
        if self.page_sizes.is_empty() {
            return;
        }
        let Some(&(width_mm, height_mm)) = self.page_sizes.get(page) else {
            return;
        };
        if bump_generation {
            self.preview_generation = self.preview_generation.wrapping_add(1);
            let _ = self
                .worker
                .send(WorkerCommand::CancelPreviews(self.preview_generation));
        }
        // Half the viewport resolution is enough for a placeholder; the pipeline fits the page
        // into this target and centers it (the frame reports the inner page rect).
        let viewport_width = self.viewport_px.0.max(1) as f64;
        let target_width = (viewport_width * 0.5).clamp(320.0, 1280.0);
        let target_height = (target_width * height_mm.max(1.0) / width_mm.max(1.0))
            .round()
            .max(1.0);
        let _ = self
            .worker
            .send(WorkerCommand::RequestPreview(PreviewFitRequest {
                page,
                width: target_width as u32,
                height: target_height as u32,
                priority,
                generation: self.preview_generation,
            }));
    }

    fn request_pipeline_tiles(&mut self) {
        if !self.pipeline_tiles || self.placements.is_empty() {
            return;
        }
        if self.tile_dpi != Some(self.dpi) {
            self.tile_dpi = Some(self.dpi);
            self.tile_generation = self.tile_generation.wrapping_add(1);
            self.tile_targets.clear();
            self.tile_inflight.clear();
        }
        if self.tile_targets.len() > 256 {
            let visible: std::collections::HashSet<TileKey> =
                self.placements.iter().map(|placement| placement.key).collect();
            self.tile_targets.retain(|key, _| visible.contains(key));
        }
        for placement in &self.placements {
            let key = placement.key;
            if self.tile_targets.contains_key(&key) || !self.tile_inflight.insert(key) {
                continue;
            }
            let priority = if key.page as usize == self.current {
                PreviewPriority::High
            } else {
                PreviewPriority::Normal
            };
            let _ = self.worker.send(WorkerCommand::RequestTile(
                TileRequest {
                    page: key.page as usize,
                    width: placement.width,
                    height: placement.height,
                    dpi: f64::from(key.dpi),
                    origin_px: (
                        f64::from(key.col * TILE_PX),
                        f64::from(key.row * TILE_PX),
                    ),
                    priority,
                    generation: self.tile_generation,
                },
                key,
            ));
        }
    }

    fn store_preview(&mut self, page: usize, data: PreviewData) {
        self.previews.insert(page, data);
        let next = page + 1;
        if next < self.page_sizes.len() && !self.previews.contains_key(&next) {
            self.request_preview_for(next, PreviewPriority::Low, false);
        }
    }

    fn preview_image(&self) -> Option<PreviewImage> {
        let data = self.previews.get(&self.current)?;
        let layout = self.layout.as_ref()?;
        let slot = layout.slots.iter().find(|slot| slot.page == data.page)?;
        let dpr = f64::from(self.dpr.max(0.5));
        let viewport_width = self.viewport_px.0.max(1) as f64;
        let viewport_height = self.viewport_px.1.max(1) as f64;
        let x0 = (slot.left_px - self.scroll.0) * dpr;
        let y0 = (slot.top_px - self.scroll.1) * dpr;
        let x1 = x0 + slot.size_px.0 * dpr;
        let y1 = y0 + slot.size_px.1 * dpr;
        let rect = [
            (2.0 * x0 / viewport_width - 1.0) as f32,
            (1.0 - 2.0 * y0 / viewport_height) as f32,
            (2.0 * x1 / viewport_width - 1.0) as f32,
            (1.0 - 2.0 * y1 / viewport_height) as f32,
        ];
        if let Some(target) = data.target.as_ref() {
            let (width_mm, height_mm) = self
                .page_sizes
                .get(data.page)
                .copied()
                .unwrap_or((210.0, 297.0));
            let page_width_px = width_mm.max(1.0) * data.dpi / 25.4;
            let page_height_px = height_mm.max(1.0) * data.dpi / 25.4;
            let target_width = f64::from(data.width.max(1));
            let target_height = f64::from(data.height.max(1));
            let uv = [
                (data.origin_px.0 / target_width).clamp(0.0, 1.0) as f32,
                (data.origin_px.1 / target_height).clamp(0.0, 1.0) as f32,
                ((data.origin_px.0 + page_width_px) / target_width).clamp(0.0, 1.0) as f32,
                ((data.origin_px.1 + page_height_px) / target_height).clamp(0.0, 1.0) as f32,
            ];
            Some(PreviewImage::Target {
                token: data.token,
                rect,
                width: data.width,
                height: data.height,
                uv,
                target: Arc::clone(&target.0),
            })
        } else {
            Some(PreviewImage::Rgba {
                token: data.token,
                rect,
                width: data.width,
                height: data.height,
                rgba: Arc::clone(data.rgba.as_ref()?),
            })
        }
    }

    fn request_hit(&mut self, point: PagePoint) {
        let _ = self.worker.send(WorkerCommand::HitTest {
            page: point.page,
            x_mm: point.x_mm,
            y_mm: point.y_mm,
        });
    }

    fn request_selection(&mut self, point: PagePoint) {
        let Some(anchor) = self.selection_anchor else {
            return;
        };
        let _ = self.worker.send(WorkerCommand::SelectTo {
            anchor,
            page: point.page,
            x_mm: point.x_mm,
            y_mm: point.y_mm,
        });
    }

    fn selection_card(&self) -> Element<'_, Message> {
        let Some(selected) = self.selected_text.as_ref() else {
            return Space::new().into();
        };
        let preview: String = selected.chars().take(160).collect();
        let card = container(
            column![
                text(format!("已选择 {} 个字符", selected.chars().count())).size(12),
                text(preview).size(11),
                row![
                    button("复制").on_press(Message::CopySelection),
                    button("关闭").on_press(Message::CloseSelection),
                ]
                .spacing(6),
            ]
            .spacing(6)
            .width(Length::Fixed(320.0)),
        )
        .padding(12)
        .style(container::bordered_box);

        column![
            Space::new().height(Length::Fill),
            row![Space::new().width(Length::Fill), card]
                .width(Length::Fill)
                .padding(16),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn overlay_quads(&self) -> Vec<OverlayQuad> {
        let viewport_width = self.viewport_px.0.max(1) as f32;
        let viewport_height = self.viewport_px.1.max(1) as f32;
        let mut quads = Vec::new();
        let overlays = self
            .search_overlays
            .iter()
            .chain(self.selection_overlays.iter());
        for overlay in overlays {
            let Some(placement) = self
                .placements
                .iter()
                .find(|placement| placement.key.page as usize == overlay.page)
            else {
                continue;
            };
            let origin_x = placement.x as f32 - (placement.key.col * TILE_PX) as f32;
            let origin_y = placement.y as f32 - (placement.key.row * TILE_PX) as f32;
            let scale = placement.key.dpi as f32 / 25.4;
            let color = match overlay.kind {
                OverlayKind::SearchHighlight => [1.0, 0.82, 0.2, 0.45],
                OverlayKind::Selection => [0.25, 0.5, 1.0, 0.35],
            };
            for rect in &overlay.rects {
                let x0 = origin_x + rect.x as f32 * scale;
                let y0 = origin_y + rect.y as f32 * scale;
                let x1 = x0 + rect.width.max(0.0) as f32 * scale;
                let y1 = y0 + rect.height.max(0.0) as f32 * scale;
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                quads.push(OverlayQuad {
                    rect: [
                        2.0 * x0 / viewport_width - 1.0,
                        1.0 - 2.0 * y0 / viewport_height,
                        2.0 * x1 / viewport_width - 1.0,
                        1.0 - 2.0 * y1 / viewport_height,
                    ],
                    color,
                });
            }
        }
        quads
    }

    fn settings_overlay(&self) -> Element<'_, Message> {
        let levels = [
            (CompactLevel::Off, "关闭压缩", "兼容性最好，绘制最慢"),
            (
                CompactLevel::Safe,
                "安全（默认）",
                "合并不相交图形，像素一致",
            ),
            (CompactLevel::Balanced, "均衡", "额外合并裁剪层，速度更快"),
            (CompactLevel::Aggressive, "激进", "合并相邻文本，速度最快"),
        ];
        let mut list = column![text("渲染设置").size(18)].spacing(8);
        for (level, title, description) in levels {
            let active = self.compact_level == level;
            list = list.push(
                button(
                    column![text(title).size(14), text(description).size(11)]
                        .spacing(2)
                        .align_x(Alignment::Start),
                )
                .padding([6, 10])
                .width(Length::Fill)
                .style(if active {
                    button::primary
                } else {
                    button::secondary
                })
                .on_press(Message::SetCompactLevel(level)),
            );
        }
        list = list.push(button("关闭").on_press(Message::ToggleSettings));
        container(
            container(list.width(Length::Fixed(380.0)))
                .padding(20)
                .style(container::bordered_box),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center(Length::Fill)
        .style(container::dark)
        .into()
    }

    fn font_overlay(&self) -> Element<'_, Message> {
        let status = self
            .font_status
            .clone()
            .unwrap_or_else(|| "文档缺少字体，可加载本地字体文件后重新渲染。".to_owned());
        let card = container(
            column![
                text("缺少字体").size(18),
                text(status).size(12),
                row![
                    button("选择字体文件").on_press(Message::LoadFonts),
                    button("忽略").on_press(Message::FontIgnore),
                ]
                .spacing(8),
            ]
            .spacing(10)
            .width(Length::Fixed(360.0)),
        )
        .padding(20)
        .style(container::bordered_box);
        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .center(Length::Fill)
            .style(container::dark)
            .into()
    }

    fn password_overlay(&self) -> Element<'_, Message> {
        let Some(prompt) = self.password.as_ref() else {
            return Space::new().into();
        };
        let card = container(
            column![
                text("加密文档").size(18),
                text(prompt.message.clone()).size(13),
                text_input("密码", &prompt.input)
                    .secure(true)
                    .on_input(Message::PasswordInput)
                    .on_submit(Message::PasswordSubmit),
                row![
                    button("打开").on_press(Message::PasswordSubmit),
                    button("取消").on_press(Message::PasswordCancel),
                ]
                .spacing(8),
            ]
            .spacing(10)
            .width(Length::Fixed(320.0)),
        )
        .padding(20)
        .style(container::bordered_box);

        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .center(Length::Fill)
            .style(container::dark)
            .into()
    }
}

/// Join per-glyph text items into readable text.
///
/// Some documents (OFD converted from PDF) store one character per text item, so the raw
/// selection is one character per line; those lines are concatenated. Documents with real
/// line items keep their line breaks.
fn normalize_selection(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    let per_glyph = lines.len() > 1 && lines.iter().all(|line| line.chars().count() <= 1);
    if per_glyph {
        lines.concat()
    } else {
        lines.join("\n")
    }
}

fn compact_label(level: CompactLevel) -> &'static str {
    match level {
        CompactLevel::Off => "关闭",
        CompactLevel::Safe => "安全",
        CompactLevel::Balanced => "均衡",
        CompactLevel::Aggressive => "激进",
    }
}

fn recent_file() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .unwrap_or_else(std::env::temp_dir);
    base.join("ofdbox-reader").join("recent.txt")
}

fn load_recent() -> Vec<PathBuf> {
    let Ok(contents) = std::fs::read_to_string(recent_file()) else {
        return Vec::new();
    };
    contents
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| PathBuf::from(line.trim()))
        .take(16)
        .collect()
}

fn save_recent(paths: &[PathBuf]) {
    let file = recent_file();
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let contents: String = paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let _ = std::fs::write(file, contents);
}

fn note_recent(paths: &mut Vec<PathBuf>, path: PathBuf) {
    paths.retain(|existing| existing != &path);
    paths.insert(0, path);
    paths.truncate(12);
    save_recent(paths);
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn flatten_outline(items: &[OutlineItem], depth: usize, out: &mut Vec<(usize, String, usize)>) {
    for item in items {
        out.push((depth, item.title.clone(), item.destination.page));
        flatten_outline(&item.children, depth + 1, out);
    }
}

fn key_message(key: keyboard::Key<&str>, app: &App) -> Option<Message> {
    use keyboard::Key;
    use keyboard::key::Named;
    match key {
        Key::Named(Named::ArrowLeft) | Key::Named(Named::PageUp) => Some(Message::PrevPage),
        Key::Named(Named::ArrowRight) | Key::Named(Named::PageDown) | Key::Named(Named::Space) => {
            Some(Message::NextPage)
        }
        Key::Named(Named::Home) => Some(Message::GoToPage(0)),
        Key::Named(Named::End) => Some(Message::GoToPage(app.page_sizes.len().saturating_sub(1))),
        Key::Named(Named::Escape) => Some(Message::PasswordCancel),
        Key::Character(character) => match character {
            "+" | "=" => Some(Message::ZoomIn),
            "-" | "_" => Some(Message::ZoomOut),
            "0" => Some(Message::SetMode(DisplayMode::ActualSize)),
            "f" | "F" => Some(Message::SetMode(DisplayMode::FitWidth)),
            "p" | "P" => Some(Message::SetMode(DisplayMode::FitPage)),
            "c" | "C" => Some(Message::ToggleContinuous(!app.continuous)),
            "o" | "O" => Some(Message::OpenFile),
            _ => None,
        },
        _ => None,
    }
}

struct StderrLogger;

impl log::Log for StderrLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!(
                "[{level} {target}] {args}",
                level = record.level(),
                target = record.target(),
                args = record.args()
            );
        }
    }

    fn flush(&self) {}
}

fn install_logger() {
    // Diagnostic switch: enables wgpu/iced logs on stderr without pulling in env_logger.
    let Some(filter) = std::env::var_os("OFDBOX_LOG") else {
        return;
    };
    let filter = filter.to_string_lossy();
    let _ = log::set_logger(&StderrLogger);
    log::set_max_level(if filter.contains("debug") {
        log::LevelFilter::Debug
    } else if filter.contains("trace") {
        log::LevelFilter::Trace
    } else {
        log::LevelFilter::Info
    });
}

fn main() -> iced::Result {
    install_logger();
    iced::application(App::new, App::update, App::view)
        .title("OFDBox Reader · iced")
        .window_size(Size::new(1200.0, 860.0))
        .theme(App::theme)
        .subscription(App::subscription)
        .run()
}
