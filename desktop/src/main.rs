//! OFDBox Reader desktop app on iced + wgpu 27.
//!
//! The document lives on a background thread (`worker`); the UI thread owns the display state
//! (`DisplayState`, plain `Send` data) and gets layout/tile placements from its frame plan.
//! Tiles are rendered by folio's wgpu backend into textures shared with iced (`page_view`).

// Avoid an extra console window on Windows release builds. Debug builds keep the console
// for diagnostics.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(feature = "alloc-trace")]
mod alloc_trace;
mod config;
mod page_view;
mod ui;
mod worker;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use iced::futures::channel::mpsc::{Receiver, Sender, UnboundedReceiver};
use iced::futures::{SinkExt, Stream, StreamExt};
use iced::keyboard;
use iced::mouse;
use iced::widget::pick_list;
use iced::widget::shader;
use iced::widget::{
    Space, button, column, container, image, mouse_area, row, scrollable, stack, text, text_input,
    toggler,
};
use iced::window;
use iced::{
    Alignment, Border, Color, ContentFit, Element, Length, Padding, Shadow, Size, Subscription,
    Task, Theme, Vector,
};

use ui::{Glyph, Icon, Skin};

use ofdbox_folio::ir::{CompactLevel, Scene};
use ofdbox_reader_core::{AttachmentId, AttachmentInfo, OutlineItem, SearchHitInfo, TextPosition};
use ofdbox_reader_view::{
    DisplayMode, DisplayState, FramePlan, OverlayKind, PageOverlay, PreviewFitRequest,
    PreviewPriority, TILE_PX, TileKey, TileRequest, clamp_zoom, dpi_bucket,
};

use page_view::{
    OverlayQuad, PageEvent, PagePoint, PageScene, PointerKind, PreviewImage, RenderMode,
};
use worker::{SharedTarget, WorkerCommand, WorkerEvent};

/// Window chrome measurements, in logical pixels.
///
/// The window uses a custom title bar, so the in-app chrome owns the title bar, command
/// bar and status bar. Each row owns its hairline, hence the one-pixel-short constants.
const TITLEBAR_HEIGHT: f32 = 40.0;
const COMMAND_BAR_HEIGHT: f32 = 55.0;
const STATUS_HEIGHT: f32 = 25.0;
/// Total vertical space consumed by the chrome rows, hairlines included.
const CHROME_HEIGHT: f32 = TITLEBAR_HEIGHT + COMMAND_BAR_HEIGHT + STATUS_HEIGHT + 3.0;
const RAIL_WIDTH: f32 = 52.0;
const SIDEBAR_WIDTH: f32 = 288.0;
const SCROLL_STEP: f64 = 48.0;
/// Characters of the document title shown in the command bar before it is elided.
const TITLE_CHARS: usize = 18;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Thumbnails,
    Outline,
    Attachments,
    Search,
    Recent,
}

impl SidebarTab {
    const ALL: [Self; 5] = [
        Self::Thumbnails,
        Self::Outline,
        Self::Attachments,
        Self::Search,
        Self::Recent,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Thumbnails => "缩略图",
            Self::Outline => "大纲",
            Self::Attachments => "附件",
            Self::Search => "搜索",
            Self::Recent => "最近",
        }
    }

    /// Glyph shown on the tool rail.
    fn icon(self) -> Glyph {
        match self {
            Self::Thumbnails => Glyph::Grid,
            Self::Outline => Glyph::List,
            Self::Attachments => Glyph::File,
            Self::Search => Glyph::Search,
            Self::Recent => Glyph::Clock,
        }
    }
}

/// Zoom mode wrapper so the mode can be offered through a `pick_list` (needs `Display`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ZoomMode(DisplayMode);

impl ZoomMode {
    /// Short caption for the command bar (`DisplayMode::label` is a full sentence).
    fn short(self) -> &'static str {
        match self.0 {
            DisplayMode::ActualSize => "1:1",
            DisplayMode::FitWidth => "适宽",
            DisplayMode::FitHeight => "适高",
            DisplayMode::FitPage => "整页",
            DisplayMode::Custom => "自定义",
        }
    }
}

impl std::fmt::Display for ZoomMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.short())
    }
}

const ZOOM_MODES: [ZoomMode; 4] = [
    ZoomMode(DisplayMode::ActualSize),
    ZoomMode(DisplayMode::FitWidth),
    ZoomMode(DisplayMode::FitHeight),
    ZoomMode(DisplayMode::FitPage),
];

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

/// How many thumbnail requests to keep in flight at once; the next batch is pumped
/// whenever one of them completes. Keeping this small bounds both memory and the delay
/// that thumbnail rendering adds to page loads on the shared worker thread.
const THUMBNAIL_BATCH: usize = 4;
/// Height of one thumbnail row: card, page label and button padding.
const THUMB_ROW_HEIGHT: f32 = 190.0;
/// Vertical gap between two thumbnail rows.
const THUMB_ROW_GAP: f32 = 12.0;
/// Distance between the top edges of two consecutive thumbnail rows.
const THUMB_ROW_PITCH: f32 = THUMB_ROW_HEIGHT + THUMB_ROW_GAP;
/// Rows rendered above and below the viewport so scrolling stays smooth.
const THUMB_RENDER_BUFFER_ROWS: usize = 2;

/// Editable copy of the settings shown in the preferences dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SettingsDraft {
    compact_level: CompactLevel,
    render_mode: RenderMode,
    dark: bool,
    memory: config::MemoryConfig,
    custom_open: bool,
}

impl SettingsDraft {
    fn defaults() -> Self {
        Self {
            compact_level: CompactLevel::Safe,
            render_mode: RenderMode::Gpu,
            dark: true,
            memory: config::MemoryConfig::default(),
            custom_open: false,
        }
    }

    fn from_current(
        compact_level: CompactLevel,
        render_mode: RenderMode,
        dark: bool,
        memory: config::MemoryConfig,
    ) -> Self {
        Self {
            compact_level,
            render_mode,
            dark,
            memory,
            custom_open: memory.profile().is_none(),
        }
    }

    fn memory_label(&self) -> String {
        match self.memory.profile() {
            Some(config::MemoryProfile::Balanced) => "均衡（默认）".to_owned(),
            Some(profile) => profile.label().to_owned(),
            None => "自定义".to_owned(),
        }
    }

    fn memory_helper(&self) -> String {
        match self.memory.profile() {
            Some(profile) => format!("{}{}", profile.label(), profile.summary()),
            None => format!(
                "自定义：页面 {}MB · 图片 {}MB · 瓦片 {}MB（重启生效）",
                self.memory.page_cache_mb, self.memory.image_cache_mb, self.memory.tile_cache_mb
            ),
        }
    }
}

/// Reader state hidden while the iced window is in presentation mode.
struct PresentationSnapshot {
    mode: DisplayMode,
    zoom: f64,
    continuous: bool,
    current_page: usize,
}

struct App {
    worker: worker::WorkerHandle,
    window_id: Option<window::Id>,
    window_size: (f32, f32),
    dpr: f32,
    /// A window drag is in progress: keep the previous frame anchored until it settles.
    resize_pending: bool,
    /// Bumped on every resize event; a settle tick only applies to the latest generation.
    resize_generation: u64,
    /// Bumped whenever the visible page set changes; stale page-load commands are dropped.
    view_generation: u64,
    /// Last scrollbar-drag refresh; pointer moves are coalesced to display refresh rate.
    last_drag_refresh: Option<std::time::Instant>,

    path: Option<PathBuf>,
    doc_name: String,
    session: u64,
    /// View parameters, layout and frame planning: the single source of truth for the UI thread.
    display: DisplayState,
    /// Last frame plan computed from `display`.
    frame: FramePlan,
    pages: HashMap<u32, Arc<Scene>>,
    render_mode: RenderMode,

    outline: Vec<OutlineItem>,
    attachments: Vec<AttachmentInfo>,
    thumbnails: HashMap<usize, image::Handle>,
    /// Thumbnails requested from the worker but not received yet.
    thumbnails_inflight: HashSet<usize>,
    /// Pages whose thumbnail failed; they are shown as placeholders and not retried.
    thumbnails_failed: HashSet<usize>,
    /// Pages the worker should keep rendering thumbnails for (shared with the worker thread).
    thumbnail_focus: worker::ThumbnailFocus,
    /// Vertical scroll offset of the thumbnails panel in CSS pixels.
    thumbnail_scroll: f32,
    /// Height of the thumbnails scrollable viewport in CSS pixels (0 until reported).
    thumbnail_viewport_height: f32,
    sidebar: Option<SidebarTab>,
    search_query: String,
    search_hits: Vec<SearchHitInfo>,
    search_overlays: Vec<PageOverlay>,
    selection_overlays: Vec<PageOverlay>,
    settings_open: bool,
    settings_draft: SettingsDraft,
    compact_level: CompactLevel,
    /// Buffers and retention limits loaded from the user configuration.
    memory: config::MemoryConfig,
    missing_fonts: bool,
    pending_fonts: bool,
    font_status: Option<String>,
    selection_anchor: Option<TextPosition>,
    selected_text: Option<String>,
    /// Canvas tool selected in the command bar.
    tool: Tool,
    /// Last pointer position of an in-progress hand-tool drag (CSS px inside the page area).
    pan_last: Option<(f32, f32)>,
    /// Last known cursor position in window logical px.
    cursor: Option<(f32, f32)>,
    /// Full-window, single-page slideshow mode.
    presenting: bool,
    presentation_hud: bool,
    presentation_hud_deadline: Option<Instant>,
    presentation_snapshot: Option<PresentationSnapshot>,
    /// Scrollbar drag: pointer offset inside the thumb, CSS px.
    scrollbar_grab: Option<f32>,
    recent: Vec<PathBuf>,
    previews: HashMap<usize, PreviewData>,
    preview_generation: u64,
    preview_requested: Option<usize>,
    preview_only: bool,
    /// Diagnostic switch: never draw the pipeline preview (a wrong preview can look like
    /// misaligned tiles, so it must be possible to switch it off).
    no_preview: bool,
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

static WORKER_RECEIVER: OnceLock<Mutex<Option<Receiver<WorkerEvent>>>> = OnceLock::new();

/// Debounced resize requests posted by the UI on every window resize event.
static RESIZE_REQUEST: OnceLock<std::sync::mpsc::Sender<u64>> = OnceLock::new();
/// Debounced resize ticks delivered back into the app message loop.
static RESIZE_RECEIVER: OnceLock<Mutex<Option<UnboundedReceiver<Message>>>> = OnceLock::new();

fn resize_event_stream() -> impl Stream<Item = Message> {
    iced::stream::channel(8, |mut output: Sender<Message>| async move {
        let receiver = RESIZE_RECEIVER
            .get()
            .and_then(|slot| slot.lock().ok().and_then(|mut slot| slot.take()));
        let Some(mut receiver) = receiver else {
            return;
        };
        while let Some(message) = receiver.next().await {
            if output.send(message).await.is_err() {
                break;
            }
        }
    })
}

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

/// Canvas interaction mode offered by the command bar.
///
/// Only the selection is tracked for now: the page view does not act on the mode yet, so the
/// buttons are UI state only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Select,
    Hand,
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
    SetDraftCompact(CompactLevel),
    SetDraftRenderMode(RenderMode),
    SetDraftTheme(bool),
    SetDraftMemoryProfile(config::MemoryProfile),
    ToggleCustomMemory,
    AdjustDraftMemory(config::MemoryField, i32),
    ResetSettingsDraft,
    CancelSettings,
    SaveSettings,
    LoadFonts,
    FontIgnore,
    ToggleSidebar(SidebarTab),
    CloseSidebar,
    /// The thumbnails sidebar scrolled (absolute offset and viewport height in CSS pixels).
    ThumbnailsScrolled {
        offset_y: f32,
        viewport_height: f32,
    },
    SetTool(Tool),
    SearchChanged(String),
    SearchSubmit,
    Scroll(mouse::ScrollDelta),
    CursorMoved(f32, f32),
    Resize(Size),
    /// The window size has been stable for the debounce delay; rebuild the frame plan.
    ResizeTick(u64),
    WindowFound(Option<window::Id>),
    StartPresentation {
        from_start: bool,
    },
    ExitPresentation,
    PresentationShowHud,
    PresentationFrame,
    WindowDrag,
    WindowMinimize,
    WindowMaximize,
    WindowClose,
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
        let memory = config::MemoryConfig::load();
        ofdbox_reader_view::init_shared_image_budget(memory.image_cache_bytes());
        let (sender, receiver) = iced::futures::channel::mpsc::channel(32);
        let thumbnail_focus = Arc::new(Mutex::new(HashSet::new()));
        let worker = worker::spawn(sender, Arc::clone(&thumbnail_focus));
        let _ = WORKER_RECEIVER.set(Mutex::new(Some(receiver)));

        // Debounced window resizes: a helper thread waits for 120 ms of quiescence after the last
        // request (coalescing the ones that arrived meanwhile) and posts a single tick back into
        // the message loop, so dragging never rebuilds the frame plan per frame.
        let (resize_request, resize_requests) = std::sync::mpsc::channel::<u64>();
        let (resize_messages, resize_receiver) =
            iced::futures::channel::mpsc::unbounded::<Message>();
        let _ = RESIZE_REQUEST.set(resize_request);
        let _ = RESIZE_RECEIVER.set(Mutex::new(Some(resize_receiver)));
        std::thread::Builder::new()
            .name("ofdbox-resize".to_owned())
            .spawn(move || {
                let requests = resize_requests;
                while let Ok(mut generation) = requests.recv() {
                    std::thread::sleep(std::time::Duration::from_millis(120));
                    // Coalesce the requests that arrived while sleeping; only the newest one may
                    // settle the drag.
                    while let Ok(newer) = requests.try_recv() {
                        generation = newer;
                    }
                    if resize_messages
                        .unbounded_send(Message::ResizeTick(generation))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .ok();

        let mut app = Self {
            worker,
            window_id: None,
            window_size: (1200.0, 860.0),
            dpr: 1.0,
            resize_pending: false,
            resize_generation: 0,
            view_generation: 0,
            last_drag_refresh: None,
            path: None,
            doc_name: String::new(),
            session: 0,
            display: DisplayState::new(),
            frame: FramePlan::empty(),
            pages: HashMap::new(),
            render_mode: RenderMode::Gpu,
            outline: Vec::new(),
            attachments: Vec::new(),
            thumbnails: HashMap::new(),
            thumbnails_inflight: HashSet::new(),
            thumbnails_failed: HashSet::new(),
            thumbnail_focus,
            thumbnail_scroll: 0.0,
            thumbnail_viewport_height: 0.0,
            sidebar: Some(SidebarTab::Thumbnails),
            search_query: String::new(),
            search_hits: Vec::new(),
            search_overlays: Vec::new(),
            selection_overlays: Vec::new(),
            settings_open: false,
            settings_draft: SettingsDraft::defaults(),
            compact_level: CompactLevel::Safe,
            memory,
            missing_fonts: false,
            pending_fonts: false,
            font_status: None,
            selection_anchor: None,
            selected_text: None,
            tool: Tool::Hand,
            pan_last: None,
            cursor: None,
            presenting: false,
            presentation_hud: false,
            presentation_hud_deadline: None,
            presentation_snapshot: None,
            scrollbar_grab: None,
            recent: load_recent(),
            previews: HashMap::new(),
            preview_generation: 0,
            preview_requested: None,
            preview_only: false,
            no_preview: false,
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
                "--no-preview" => {
                    app.no_preview = true;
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
                page_cache_bytes: app.memory.page_cache_bytes(),
                image_cache_bytes: app.memory.image_cache_bytes() as usize,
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
        if self.presenting {
            return (f64::from(self.window_size.0), f64::from(self.window_size.1));
        }
        let sidebar = if self.sidebar.is_some() {
            SIDEBAR_WIDTH
        } else {
            0.0
        };
        (
            f64::from((self.window_size.0 - RAIL_WIDTH - sidebar).max(120.0)),
            f64::from((self.window_size.1 - CHROME_HEIGHT).max(120.0)),
        )
    }

    /// Read-only view accessors: `DisplayState` is the single owner of these parameters.
    fn current(&self) -> usize {
        self.display.current_page()
    }

    fn mode(&self) -> DisplayMode {
        self.display.mode()
    }

    fn continuous(&self) -> bool {
        self.display.continuous()
    }

    fn scroll(&self) -> (f64, f64) {
        self.display.scroll()
    }

    fn page_sizes(&self) -> &[(f64, f64)] {
        self.display.page_sizes()
    }

    fn viewport_px(&self) -> (u32, u32) {
        self.display.viewport_px()
    }

    fn dpi(&self) -> u32 {
        dpi_bucket(self.display.dpi())
    }

    /// Scrollbar geometry in CSS px inside the page area:
    /// `(track_left, thumb_top, thumb_height, viewport_height, content_height)`. `None` when the
    /// content fits (nothing to scroll).
    fn scrollbar_metrics(&self) -> Option<(f32, f32, f32, f32, f32)> {
        let (viewport_width, viewport_height) = self.viewport_css();
        let viewport_width = viewport_width as f32;
        let viewport_height = viewport_height as f32;
        let content_height = self.frame.layout.total_height_px as f32;
        if content_height <= viewport_height + 1.0 {
            return None;
        }
        let thumb_height = (viewport_height * viewport_height / content_height)
            .max(28.0)
            .min(viewport_height);
        let max_scroll = (content_height - viewport_height).max(1.0);
        let scroll = self.scroll().1 as f32;
        let thumb_top = (scroll / max_scroll) * (viewport_height - thumb_height);
        Some((
            viewport_width - 14.0,
            thumb_top,
            thumb_height,
            viewport_height,
            content_height,
        ))
    }

    /// Scrollbar hit test + drag: returns true when the pointer was consumed by the scrollbar.
    fn handle_scrollbar_pointer(&mut self, kind: PointerKind, screen: (f32, f32)) -> bool {
        let Some((track_left, thumb_top, thumb_height, viewport_height, content_height)) =
            self.scrollbar_metrics()
        else {
            self.scrollbar_grab = None;
            return false;
        };
        if screen.0 < track_left - 6.0 {
            self.scrollbar_grab = None;
            return false;
        }
        match kind {
            PointerKind::Press => {
                let grab = if screen.1 >= thumb_top && screen.1 <= thumb_top + thumb_height {
                    screen.1 - thumb_top
                } else {
                    thumb_height * 0.5
                };
                self.scrollbar_grab = Some(grab);
                self.last_drag_refresh = None;
                self.scroll_from_thumb(
                    screen.1 - grab,
                    thumb_height,
                    viewport_height,
                    content_height,
                );
                true
            }
            PointerKind::Move => {
                let Some(grab) = self.scrollbar_grab else {
                    return false;
                };
                self.scroll_from_thumb(
                    screen.1 - grab,
                    thumb_height,
                    viewport_height,
                    content_height,
                );
                true
            }
            PointerKind::Release => {
                let active = self.scrollbar_grab.is_some();
                self.scrollbar_grab = None;
                if active {
                    self.last_drag_refresh = None;
                    self.refresh_plan();
                }
                active
            }
        }
    }

    fn scroll_from_thumb(
        &mut self,
        thumb_top: f32,
        thumb_height: f32,
        viewport_height: f32,
        content_height: f32,
    ) {
        let travel = (viewport_height - thumb_height).max(1.0);
        let ratio = (thumb_top / travel).clamp(0.0, 1.0) as f64;
        let max_scroll = f64::from((content_height - viewport_height).max(0.0));
        let scroll = self.scroll();
        self.display.set_scroll((scroll.0, ratio * max_scroll));
        // Pointer moves arrive far faster than frames. Coalesce them to roughly 60 Hz so a
        // drag cannot allocate a new frame plan / page-load batch per raw event.
        let now = std::time::Instant::now();
        let due = self
            .last_drag_refresh
            .is_none_or(|last| now.duration_since(last).as_millis() >= 16);
        if self.scrollbar_grab.is_none() || due {
            self.last_drag_refresh = Some(now);
            self.refresh_plan();
        }
    }

    /// Existing overlays plus the scrollbar track and thumb.
    fn overlay_quads_with_scrollbar(&self) -> Vec<OverlayQuad> {
        let mut quads = self.overlay_quads();
        let Some((track_left, thumb_top, thumb_height, _viewport_height, _content_height)) =
            self.scrollbar_metrics()
        else {
            return quads;
        };
        let dpr = f64::from(self.dpr.max(0.25)) as f32;
        let (viewport_w, viewport_h) = self.viewport_px();
        let viewport_w = viewport_w.max(1) as f32;
        let viewport_h = viewport_h.max(1) as f32;
        let ndc_x = |x: f32| 2.0 * (x * dpr) / viewport_w - 1.0;
        let ndc_y = |y: f32| 1.0 - 2.0 * (y * dpr) / viewport_h;
        let x_left = track_left;
        let x_right = track_left + 8.0;
        quads.push(OverlayQuad {
            rect: [
                ndc_x(x_left),
                ndc_y(0.0),
                ndc_x(x_right),
                ndc_y(self.viewport_css().1 as f32),
            ],
            color: [0.55, 0.57, 0.60, 0.16],
        });
        quads.push(OverlayQuad {
            rect: [
                ndc_x(x_left),
                ndc_y(thumb_top),
                ndc_x(x_right),
                ndc_y(thumb_top + thumb_height),
            ],
            color: [0.62, 0.65, 0.70, 0.85],
        });
        quads
    }

    /// Whether the cursor is over the page canvas (right of the rail/sidebar, below the
    /// command bar and above the status bar).
    fn cursor_in_page_area(&self) -> bool {
        let Some((x, y)) = self.cursor else {
            return true;
        };
        let sidebar = if self.sidebar.is_some() {
            SIDEBAR_WIDTH
        } else {
            0.0
        };
        let left = RAIL_WIDTH + sidebar;
        let top = CHROME_HEIGHT - STATUS_HEIGHT;
        x >= left && y >= top && y <= self.window_size.1 - STATUS_HEIGHT
    }

    /// Viewport in device pixels for the live window.
    ///
    /// While a resize is pending the frame plan still describes the old viewport; using the live
    /// size for the NDC mapping keeps the previous frame at its original pixel positions instead
    /// of stretching it across the larger target.
    fn live_viewport_px(&self) -> (u32, u32) {
        if !self.resize_pending {
            return self.viewport_px();
        }
        let (width, height) = self.viewport_css();
        let dpr = f64::from(self.dpr.max(0.25));
        (
            (width * dpr).round().max(1.0) as u32,
            (height * dpr).round().max(1.0) as u32,
        )
    }

    /// Visible page slots as NDC paper rectangles.
    ///
    /// Drawn before the tiles, so a page flip shows a paper page immediately instead of the dark
    /// app background while the first tiles are still rendering.
    fn paper_quads(&self) -> Vec<[f32; 4]> {
        let (viewport_w, viewport_h) = self.live_viewport_px();
        let viewport_w = viewport_w.max(1) as f64;
        let viewport_h = viewport_h.max(1) as f64;
        let (scroll_x, scroll_y) = self.scroll();
        let dpr = f64::from(self.dpr.max(0.25));
        let mut quads = Vec::new();
        for slot in &self.frame.layout.slots {
            let x0 = (slot.left_px - scroll_x) * dpr;
            let y0 = (slot.top_px - scroll_y) * dpr;
            let x1 = x0 + slot.size_px.0 * dpr;
            let y1 = y0 + slot.size_px.1 * dpr;
            if x1 < 0.0 || y1 < 0.0 || x0 > viewport_w || y0 > viewport_h {
                continue;
            }
            quads.push([
                (2.0 * x0 / viewport_w - 1.0) as f32,
                (1.0 - 2.0 * y0 / viewport_h) as f32,
                (2.0 * x1 / viewport_w - 1.0) as f32,
                (1.0 - 2.0 * y1 / viewport_h) as f32,
            ]);
        }
        quads
    }

    fn refresh_plan(&mut self) {
        self.view_generation = self.view_generation.wrapping_add(1);
        self.worker.set_page_generation(self.view_generation);
        // Fit modes resolve their zoom inside `DisplayState`, so no local zoom math is needed.
        self.display.set_viewport(self.viewport_css(), self.dpr);
        self.frame = self.display.plan();
        if self.display.page_sizes().is_empty() {
            return;
        }
        if self.display.continuous() {
            let page = self.display.visible_page_at_center();
            self.display.note_visible_page(page);
        }
        self.page_mm = self
            .display
            .page_sizes()
            .get(self.display.current_page())
            .copied();

        self.request_pipeline_tiles();

        let dragging = self.scrollbar_grab.is_some();
        let current = self.display.current_page();
        if !dragging
            && !self.previews.contains_key(&current)
            && self.preview_requested != Some(current)
        {
            self.preview_requested = Some(current);
            self.request_preview_for(current, PreviewPriority::High, true);
        }

        let mut requested = std::collections::HashSet::new();
        for placement in &self.frame.placements {
            let page = placement.key.page;
            if dragging && page as usize != current {
                continue;
            }
            if !self.pages.contains_key(&page) && requested.insert(page) {
                self.worker.send_page(WorkerCommand::LoadPage {
                    page: page as usize,
                    generation: self.view_generation,
                });
            }
        }
        // A presentation advances one page at a time; load both neighbours so stepping is quick.
        if self.presenting {
            let count = self.display.page_count();
            let current = self.display.current_page();
            for target in [current.saturating_sub(1), current + 1] {
                if target == current || target >= count {
                    continue;
                }
                let page = target as u32;
                if self.pages.contains_key(&page) || requested.contains(&page) {
                    continue;
                }
                self.worker.send_page(WorkerCommand::LoadPage {
                    page: target,
                    generation: self.view_generation,
                });
            }
        }
        self.evict_scenes();
        self.evict_previews();
    }

    /// Keeps scenes that the current frame draws plus a modest margin for scrolling.
    fn evict_scenes(&mut self) {
        let placement_pages = self
            .frame
            .placements
            .iter()
            .map(|placement| placement.key.page);
        let keep = scenes_to_keep(
            placement_pages,
            self.display.current_page(),
            self.page_sizes().len(),
            self.memory.scene_pages,
        );
        self.pages.retain(|page, _| keep.contains(page));
    }

    /// Keeps only previews near the current page; previews are placeholders, not a cache of the
    /// whole document.
    fn evict_previews(&mut self) {
        let keep = preview_retain_range(
            self.display.current_page(),
            self.page_sizes().len(),
            self.memory.preview_pages,
        );
        self.previews.retain(|page, _| keep.contains(page));
        if let Some(requested) = self.preview_requested
            && !keep.contains(&requested)
        {
            self.preview_requested = None;
        }
    }

    fn apply_zoom(&mut self, requested: f64) {
        let old = self.display.zoom();
        let new = clamp_zoom(requested);
        let (width, height) = self.viewport_css();
        let scroll = self.display.scroll();
        let center = (scroll.0 + width * 0.5, scroll.1 + height * 0.5);
        let ratio = new / old.max(0.01);
        self.display.set_zoom(new);
        self.display.set_scroll((
            (center.0 * ratio - width * 0.5).max(0.0),
            (center.1 * ratio - height * 0.5).max(0.0),
        ));
        self.refresh_plan();
    }

    fn set_mode(&mut self, mode: DisplayMode) {
        self.display.set_mode(mode);
        self.display.set_scroll((0.0, 0.0));
        self.refresh_plan();
    }

    fn step(&mut self, delta: i32) {
        if self.display.page_count() == 0 {
            return;
        }
        if self.display.continuous() {
            let dy = f64::from(delta) * self.viewport_css().1 * 0.9;
            let scroll = self.display.scroll();
            self.display
                .set_scroll((scroll.0, (scroll.1 + dy).max(0.0)));
            self.refresh_plan();
        } else {
            let last = self.display.page_count().saturating_sub(1);
            let current = self.display.current_page();
            let next = if delta < 0 {
                current.saturating_sub(delta.unsigned_abs() as usize)
            } else {
                current.saturating_add(delta as usize).min(last)
            };
            self.go_to_page(next);
        }
    }

    fn go_to_page(&mut self, page: usize) {
        let count = self.display.page_count();
        if count == 0 {
            return;
        }
        self.display.set_current_page(page.min(count - 1));
        if self.display.continuous() {
            let current = self.display.current_page();
            self.display.scroll_to_page(current);
        } else {
            self.display.set_scroll((0.0, 0.0));
        }
        self.refresh_plan();
    }

    fn scroll_by(&mut self, dy: f64) {
        self.display.scroll_by(0.0, dy);
        self.refresh_plan();
    }

    fn thumbnail_rows(&self) -> usize {
        self.page_sizes().len().div_ceil(2)
    }

    /// Viewport height of the thumbnails panel; estimated from the window before the
    /// scrollable reports its real bounds.
    fn thumbnail_viewport_height(&self) -> f32 {
        if self.thumbnail_viewport_height > 1.0 {
            self.thumbnail_viewport_height
        } else {
            (self.window_size.1 - CHROME_HEIGHT - 64.0).max(240.0)
        }
    }

    fn thumbnail_visible_rows(&self) -> Range<usize> {
        thumbnail_visible_rows(
            self.thumbnail_scroll,
            self.thumbnail_viewport_height(),
            self.thumbnail_rows(),
        )
    }

    fn thumbnail_visible_pages(&self) -> Range<usize> {
        let rows = self.thumbnail_visible_rows();
        let count = self.page_sizes().len();
        (rows.start * 2).min(count)..(rows.end * 2).min(count)
    }

    /// Pages kept cached and requested around the viewport.
    fn thumbnail_window(&self) -> Range<usize> {
        thumbnail_page_window(
            self.thumbnail_visible_rows(),
            self.memory.thumbnail_buffer_rows,
            self.thumbnail_rows(),
            self.page_sizes().len(),
        )
    }

    /// Drops thumbnails that scrolled out of the retained window.
    fn evict_thumbnails(&mut self) {
        let window = self.thumbnail_window();
        self.thumbnails.retain(|page, _| window.contains(page));
        self.thumbnails_failed.retain(|page| window.contains(page));
    }

    /// Updates the shared thumbnail focus so the worker drops queued work that scrolled away.
    fn set_thumbnail_focus(&self, pages: &Range<usize>) {
        let mut focus = self
            .thumbnail_focus
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        focus.clear();
        focus.extend(pages.clone());
    }

    fn clear_thumbnail_focus(&self) {
        self.thumbnail_focus
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// Requests missing thumbnails for the visible pages.
    fn request_thumbnails(&mut self) {
        if self.sidebar != Some(SidebarTab::Thumbnails) {
            self.clear_thumbnail_focus();
            return;
        }
        let count = self.page_sizes().len();
        if count == 0 {
            self.clear_thumbnail_focus();
            return;
        }
        let visible = self.thumbnail_visible_pages();
        let window = self.thumbnail_window();
        // Publish the focus before sending new requests: queued requests for pages outside the
        // window are then skipped by the worker instead of being decoded.
        self.set_thumbnail_focus(&window);
        let missing = |page: usize| {
            !self.thumbnails.contains_key(&page)
                && !self.thumbnails_failed.contains(&page)
                && !self.thumbnails_inflight.contains(&page)
        };
        let mut candidates = Vec::with_capacity(THUMBNAIL_BATCH);
        for page in visible {
            if candidates.len() >= THUMBNAIL_BATCH {
                break;
            }
            if missing(page) {
                candidates.push(page);
            }
        }
        for page in candidates {
            if self
                .worker
                .send(WorkerCommand::LoadThumbnail {
                    page,
                    max_dimension: 200,
                })
                .is_ok()
            {
                self.thumbnails_inflight.insert(page);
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
            page_cache_bytes: self.memory.page_cache_bytes(),
            image_cache_bytes: self.memory.image_cache_bytes() as usize,
        });
    }

    fn when_opened(&mut self, count: usize, page_sizes: Vec<(f64, f64)>, missing_fonts: bool) {
        self.session += 1;
        let sizes = if page_sizes.is_empty() {
            vec![(210.0, 297.0); count]
        } else {
            page_sizes
        };
        self.display.reset_for_document(sizes);
        self.display.set_viewport(self.viewport_css(), self.dpr);
        self.pages.clear();
        self.thumbnails.clear();
        self.thumbnails_inflight.clear();
        self.thumbnails_failed.clear();
        self.thumbnail_scroll = 0.0;
        self.thumbnail_viewport_height = 0.0;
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
        let slides = self
            .path
            .as_ref()
            .and_then(|path| path.extension())
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pptx"));
        // Default view: presentations open as one fitted slide; other formats keep 1:1
        // actual size with continuous scrolling.
        self.display.set_continuous(!slides);
        self.display.set_mode(if slides {
            DisplayMode::FitPage
        } else {
            DisplayMode::ActualSize
        });
        if let Some(path) = self.path.clone() {
            note_recent(&mut self.recent, path);
        }
        self.status = format!("{} · {} 页", self.doc_name, count);
        self.refresh_plan();
        let _ = self.worker.send(WorkerCommand::LoadPage {
            page: 0,
            generation: self.view_generation,
        });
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

    /// Runs a window action immediately when the window id is known, or resolves it
    /// through iced when the boot lookup raced the first click.
    fn window_task(&self, action: fn(window::Id) -> Task<Message>) -> Task<Message> {
        match self.window_id {
            Some(id) => action(id),
            None => window::latest().then(move |id| match id {
                Some(id) => action(id),
                None => Task::none(),
            }),
        }
    }

    /// Set a window mode now, or once the window id is available.
    fn window_mode_task(&self, mode: window::Mode) -> Task<Message> {
        match self.window_id {
            Some(id) => window::set_mode(id, mode),
            None => window::latest().then(move |id| match id {
                Some(id) => window::set_mode(id, mode),
                None => Task::none(),
            }),
        }
    }

    fn show_presentation_hud(&mut self) {
        self.presentation_hud = true;
        self.presentation_hud_deadline = Some(Instant::now() + Duration::from_millis(2600));
    }

    fn start_presentation(&mut self, from_start: bool) -> Task<Message> {
        if self.presenting || self.display.page_count() == 0 {
            return Task::none();
        }
        self.presentation_snapshot = Some(PresentationSnapshot {
            mode: self.display.mode(),
            zoom: self.display.zoom(),
            continuous: self.display.continuous(),
            current_page: self.display.current_page(),
        });
        self.settings_open = false;
        self.selection_anchor = None;
        self.selected_text = None;
        self.selection_overlays.clear();
        self.presenting = true;
        self.show_presentation_hud();
        self.display.set_continuous(false);
        self.display.set_mode(DisplayMode::FitPage);
        if from_start {
            self.display.set_current_page(0);
        } else {
            self.display.set_current_page(
                self.presentation_snapshot
                    .as_ref()
                    .map_or(0, |s| s.current_page),
            );
        }
        self.display.set_scroll((0.0, 0.0));
        self.refresh_plan();
        self.window_mode_task(window::Mode::Fullscreen)
    }

    fn exit_presentation(&mut self) -> Task<Message> {
        if !self.presenting {
            return Task::none();
        }
        let page = self.display.current_page();
        let snapshot = self.presentation_snapshot.take();
        self.presenting = false;
        self.presentation_hud = false;
        self.presentation_hud_deadline = None;
        if let Some(snapshot) = snapshot {
            self.display.set_continuous(snapshot.continuous);
            if matches!(snapshot.mode, DisplayMode::Custom) {
                self.display.set_zoom(snapshot.zoom);
            } else {
                self.display.set_mode(snapshot.mode);
            }
            self.display.set_current_page(page);
            self.refresh_plan();
            self.go_to_page(page);
        }
        self.window_mode_task(window::Mode::Windowed)
    }

    fn presentation_step(&mut self, delta: i32) {
        let count = self.display.page_count();
        if count == 0 {
            return;
        }
        let current = self.display.current_page();
        let next = if delta < 0 {
            current.saturating_sub(delta.unsigned_abs() as usize)
        } else {
            current.saturating_add(delta as usize).min(count - 1)
        };
        if next != current {
            self.go_to_page(next);
        }
        self.show_presentation_hud();
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::OpenFileFrom(path) => {
                self.open_path(path);
            }
            Message::OpenFile => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("文档", &["ofd", "pdf", "docx", "pptx", "md"])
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
                    if std::env::var_os("OFDBOX_MEM_DEBUG").is_some() {
                        eprintln!("[mem] ui pages={}", self.pages.len());
                    }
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
                    self.thumbnails_inflight.remove(&page);
                    let window = self.thumbnail_window();
                    if window.contains(&page) {
                        self.thumbnails
                            .insert(page, image::Handle::from_rgba(width, height, rgba));
                    }
                    self.request_thumbnails();
                }
                WorkerEvent::ThumbnailSkipped { page } => {
                    self.thumbnails_inflight.remove(&page);
                    self.request_thumbnails();
                }
                WorkerEvent::ThumbnailFailed { page } => {
                    self.thumbnails_inflight.remove(&page);
                    if self.thumbnail_window().contains(&page) {
                        self.thumbnails_failed.insert(page);
                    }
                    self.request_thumbnails();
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
                    self.thumbnails_inflight.clear();
                    self.thumbnails_failed.clear();
                    self.session += 1;
                    self.missing_fonts = false;
                    self.font_status = None;
                    self.status = "已重新加载".to_owned();
                    self.refresh_plan();
                    self.request_thumbnails();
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
            Message::StartPresentation { from_start } => {
                return self.start_presentation(from_start);
            }
            Message::ExitPresentation => return self.exit_presentation(),
            Message::PresentationShowHud => self.show_presentation_hud(),
            Message::PresentationFrame => {
                if self.presenting
                    && self.presentation_hud
                    && self
                        .presentation_hud_deadline
                        .is_some_and(|deadline| Instant::now() >= deadline)
                {
                    self.presentation_hud = false;
                    self.presentation_hud_deadline = None;
                }
            }
            Message::PrevPage => {
                if self.presenting {
                    self.presentation_step(-1);
                } else {
                    self.step(-1);
                }
            }
            Message::NextPage => {
                if self.presenting {
                    self.presentation_step(1);
                } else {
                    self.step(1);
                }
            }
            Message::GoToPage(page) => {
                self.go_to_page(page);
                if self.presenting {
                    self.show_presentation_hud();
                }
            }
            Message::SetMode(mode) => self.set_mode(mode),
            Message::ZoomIn => self.apply_zoom(self.display.zoom() * 1.25),
            Message::ZoomOut => self.apply_zoom(self.display.zoom() / 1.25),
            Message::ToggleContinuous(continuous) => {
                self.display.set_continuous(continuous);
                self.display.set_scroll((0.0, 0.0));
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
            Message::ToggleSettings => {
                if self.settings_open {
                    self.settings_open = false;
                } else {
                    self.settings_draft = SettingsDraft::from_current(
                        self.compact_level,
                        self.render_mode,
                        self.dark,
                        self.memory,
                    );
                    self.settings_open = true;
                }
            }
            Message::SetDraftCompact(level) => self.settings_draft.compact_level = level,
            Message::SetDraftRenderMode(mode) => self.settings_draft.render_mode = mode,
            Message::SetDraftTheme(dark) => self.settings_draft.dark = dark,
            Message::SetDraftMemoryProfile(profile) => {
                self.settings_draft.memory = profile.config();
            }
            Message::ToggleCustomMemory => {
                self.settings_draft.custom_open = !self.settings_draft.custom_open;
            }
            Message::AdjustDraftMemory(field, step) => {
                field.adjust(&mut self.settings_draft.memory, step);
                if self.settings_draft.memory.profile().is_none() {
                    self.settings_draft.custom_open = true;
                }
            }
            Message::ResetSettingsDraft => self.settings_draft = SettingsDraft::defaults(),
            Message::CancelSettings => self.settings_open = false,
            Message::SaveSettings => {
                let draft = self.settings_draft;
                self.settings_open = false;
                self.dark = draft.dark;
                self.render_mode = draft.render_mode;
                let compact_changed = self.compact_level != draft.compact_level;
                if compact_changed {
                    self.compact_level = draft.compact_level;
                    self.pages.clear();
                    self.session += 1;
                    let _ = self
                        .worker
                        .send(WorkerCommand::SetCompactLevel(draft.compact_level));
                }
                let memory_changed = self.memory != draft.memory;
                self.memory = draft.memory;
                if memory_changed {
                    match self.memory.save() {
                        Ok(path) => {
                            self.status = format!(
                                "内存策略已保存到 {}（页面/图片缓存重启后生效）",
                                path.display()
                            );
                        }
                        Err(error) => {
                            self.status = format!("内存策略保存失败：{error}");
                        }
                    }
                }
                self.refresh_plan();
                if memory_changed {
                    self.evict_thumbnails();
                    self.evict_scenes();
                    self.request_thumbnails();
                } else if compact_changed {
                    self.status = format!("压缩级别：{}", compact_label(self.compact_level));
                } else {
                    self.status = "设置已应用".to_owned();
                }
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
                } else {
                    self.clear_thumbnail_focus();
                }
                self.refresh_plan();
            }
            Message::CloseSidebar => {
                self.sidebar = None;
                self.clear_thumbnail_focus();
                self.refresh_plan();
            }
            Message::ThumbnailsScrolled {
                offset_y,
                viewport_height,
            } => {
                if self.sidebar == Some(SidebarTab::Thumbnails) {
                    let offset = offset_y.max(0.0);
                    let height = viewport_height.max(1.0);
                    if (self.thumbnail_scroll - offset).abs() > 0.5
                        || (self.thumbnail_viewport_height - height).abs() > 0.5
                    {
                        self.thumbnail_scroll = offset;
                        self.thumbnail_viewport_height = height;
                        self.evict_thumbnails();
                        self.request_thumbnails();
                    }
                }
            }
            Message::SetTool(tool) => {
                self.tool = tool;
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
            Message::CursorMoved(x, y) => {
                self.cursor = Some((x, y));
                if self.presenting {
                    self.show_presentation_hud();
                }
            }
            Message::Scroll(delta) => {
                if self.presenting {
                    let dy = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => y,
                        mouse::ScrollDelta::Pixels { y, .. } => y / 40.0,
                    };
                    if dy < 0.0 {
                        self.presentation_step(1);
                    } else if dy > 0.0 {
                        self.presentation_step(-1);
                    }
                    return Task::none();
                }
                // The sidebar has its own scroll area; wheel events bubble app-wide, so only
                // scroll the page when the pointer is actually over the page canvas.
                if !self.cursor_in_page_area() {
                    return Task::none();
                }
                let dy = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => y,
                    mouse::ScrollDelta::Pixels { y, .. } => y / 40.0,
                };
                // Wheel deltas are negative when scrolling down.
                self.scroll_by(-f64::from(dy) * SCROLL_STEP);
            }
            Message::Resize(size) => {
                // Dragging fires this per frame. Keep the previous frame (the live viewport keeps
                // it anchored instead of stretched) and rebuild once the drag settles.
                self.window_size = (size.width, size.height);
                self.thumbnail_viewport_height = 0.0;
                self.evict_thumbnails();
                self.request_thumbnails();
                self.resize_pending = true;
                self.resize_generation = self.resize_generation.wrapping_add(1);
                if let Some(sender) = RESIZE_REQUEST.get() {
                    let _ = sender.send(self.resize_generation);
                }
            }
            Message::ResizeTick(generation) => {
                // Ignore ticks scheduled before the newest resize event: during a drag they would
                // settle mid-way and rebuild the plan, which shows up as stutter and flicker.
                if self.resize_pending && generation == self.resize_generation {
                    self.resize_pending = false;
                    self.refresh_plan();
                }
            }
            Message::WindowFound(id) => {
                self.window_id = id;
                if let Some(id) = id {
                    return window::scale_factor(id).map(Message::ScaleFactor);
                }
            }
            Message::WindowDrag => return self.window_task(window::drag),
            Message::WindowMinimize => {
                return self.window_task(|id| window::minimize(id, true));
            }
            Message::WindowMaximize => return self.window_task(window::toggle_maximize),
            Message::WindowClose => return self.window_task(window::close),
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
                        page_cache_bytes: self.memory.page_cache_bytes(),
                        image_cache_bytes: self.memory.image_cache_bytes() as usize,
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
            Message::Page(event) => {
                if !self.presenting {
                    match (self.tool, event) {
                        // Hand tool: drag the page (screen-space deltas, so it also works across pages).
                        (Tool::Hand, PageEvent::Press(point)) => {
                            if !self.handle_scrollbar_pointer(PointerKind::Press, point.screen) {
                                self.pan_last = Some(point.screen);
                            }
                        }
                        (Tool::Hand, PageEvent::Move(point)) => {
                            if self.handle_scrollbar_pointer(PointerKind::Move, point.screen) {
                                // Scrollbar drag consumed the move.
                            } else if let Some((last_x, last_y)) = self.pan_last {
                                let (x, y) = point.screen;
                                if x != last_x || y != last_y {
                                    self.display
                                        .scroll_by(-f64::from(x - last_x), -f64::from(y - last_y));
                                    self.pan_last = Some((x, y));
                                    self.refresh_plan();
                                }
                            }
                        }
                        (Tool::Hand, PageEvent::Release(_)) => {
                            self.handle_scrollbar_pointer(PointerKind::Release, (0.0, 0.0));
                            self.pan_last = None;
                        }
                        (Tool::Hand, PageEvent::Pointer(kind, screen)) => match kind {
                            PointerKind::Press => {
                                if !self.handle_scrollbar_pointer(kind, screen) {
                                    self.pan_last = Some(screen);
                                }
                            }
                            PointerKind::Move => {
                                if self.handle_scrollbar_pointer(kind, screen) {
                                    // Scrollbar drag consumed the move.
                                } else if let Some((last_x, last_y)) = self.pan_last {
                                    let (x, y) = screen;
                                    if x != last_x || y != last_y {
                                        self.display.scroll_by(
                                            -f64::from(x - last_x),
                                            -f64::from(y - last_y),
                                        );
                                        self.pan_last = Some((x, y));
                                        self.refresh_plan();
                                    }
                                }
                            }
                            PointerKind::Release => {
                                self.handle_scrollbar_pointer(kind, screen);
                                self.pan_last = None;
                            }
                        },
                        (Tool::Select, PageEvent::Pointer(kind, screen)) => {
                            self.handle_scrollbar_pointer(kind, screen);
                        }
                        (Tool::Select, PageEvent::Press(point)) => {
                            self.selection_anchor = None;
                            self.selected_text = None;
                            self.selection_overlays.clear();
                            self.request_hit(point);
                        }
                        (Tool::Select, PageEvent::Move(point)) => {
                            if self.selection_anchor.is_some() {
                                self.request_selection(point);
                            }
                        }
                        (Tool::Select, PageEvent::Release(point)) => {
                            if self.selection_anchor.is_some() {
                                self.request_selection(point);
                            }
                        }
                    }
                }
            }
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
                    if self.presenting {
                        if modifiers.control() || modifiers.alt() || modifiers.logo() {
                            return Task::none();
                        }
                        if let Some(message) = key_message(key.as_ref(), self) {
                            return self.update(message);
                        }
                        return Task::none();
                    }
                    if matches!(key.as_ref(), keyboard::Key::Named(keyboard::key::Named::F5))
                        && !modifiers.control()
                        && !modifiers.alt()
                        && !modifiers.logo()
                    {
                        return self.update(Message::StartPresentation {
                            from_start: modifiers.shift(),
                        });
                    }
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
        ui::theme(self.dark)
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            Subscription::run(worker_event_stream),
            Subscription::run(resize_event_stream),
            keyboard::listen().map(Message::Key),
            iced::event::listen_with(|event, _status, _window| match event {
                iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                    Some(Message::Scroll(delta))
                }
                iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    Some(Message::CursorMoved(position.x, position.y))
                }
                _ => None,
            }),
            window::resize_events().map(|(_, size)| Message::Resize(size)),
        ];
        // Time ticks only run while the presentation HUD is visible, so the idle slideshow
        // does not keep waking the event loop.
        if self.presenting && self.presentation_hud {
            subscriptions.push(
                iced::time::every(Duration::from_millis(200)).map(|_| Message::PresentationFrame),
            );
        }
        Subscription::batch(subscriptions)
    }

    fn presentation_view(&self) -> Element<'_, Message> {
        let area = mouse_area(self.page_area())
            .on_press(Message::NextPage)
            .on_right_press(Message::PrevPage)
            .interaction(if self.presentation_hud {
                mouse::Interaction::None
            } else {
                mouse::Interaction::Hidden
            });
        let stage = container(area)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(Color::BLACK.into()),
                ..container::Style::default()
            });
        if !self.presentation_hud {
            return stage.into();
        }
        let hud = container(
            mouse_area(self.presentation_hud_bar())
                .on_press(Message::PresentationShowHud)
                .interaction(mouse::Interaction::None),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::End)
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 22.0,
            left: 0.0,
        });
        stack![stage, hud].into()
    }

    fn presentation_hud_bar(&self) -> Element<'_, Message> {
        let page = format!("{} / {}", self.current() + 1, self.display.page_count());
        let bar = row![
            icon_button(
                Glyph::ChevronLeft,
                Color::WHITE,
                18.0,
                38.0,
                presentation_button_style,
                Message::PrevPage,
            ),
            container(label(page, 13.0, Color::WHITE))
                .width(Length::Fixed(78.0))
                .height(Length::Fixed(38.0))
                .align_x(Alignment::Center)
                .align_y(Alignment::Center),
            icon_button(
                Glyph::ChevronRight,
                Color::WHITE,
                18.0,
                38.0,
                presentation_button_style,
                Message::NextPage,
            ),
            container(Space::new())
                .width(Length::Fixed(1.0))
                .height(Length::Fixed(22.0))
                .style(|_| container::Style {
                    background: Some(Color::from_rgba(1.0, 1.0, 1.0, 0.18).into()),
                    ..container::Style::default()
                }),
            icon_button(
                Glyph::Close,
                Color::WHITE,
                15.0,
                38.0,
                presentation_button_style,
                Message::ExitPresentation,
            ),
        ]
        .spacing(2)
        .align_y(Alignment::Center);
        container(bar)
            .padding([4, 8])
            .style(|_| container::Style {
                background: Some(Color::from_rgba(0.07, 0.08, 0.10, 0.82).into()),
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.14),
                    width: 1.0,
                    radius: 999.0.into(),
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.35),
                    offset: Vector::new(0.0, 8.0),
                    blur_radius: 26.0,
                },
                ..container::Style::default()
            })
            .into()
    }

    fn view(&self) -> Element<'_, Message> {
        if self.presenting {
            return self.presentation_view();
        }
        let skin = Skin::new(self.dark);

        let mut body = row![self.rail(skin)]
            .width(Length::Fill)
            .height(Length::Fill);
        if self.sidebar.is_some() {
            body = body.push(self.panel(skin));
        }
        body = body.push(self.stage(skin));

        let base = column![
            self.title_bar(skin),
            hairline(skin),
            self.command_bar(skin),
            hairline(skin),
            body,
            hairline(skin),
            self.status_bar(skin),
        ]
        .width(Length::Fill)
        .height(Length::Fill);

        let mut content: Element<'_, Message> = base.into();
        if self.selected_text.is_some() {
            content = stack![content, self.selection_card(skin)].into();
        }
        if self.password.is_some() {
            content = stack![content, self.password_overlay(skin)].into();
        } else if self.settings_open {
            content = stack![content, self.settings_overlay(skin)].into();
        } else if self.missing_fonts {
            content = stack![content, self.font_overlay(skin)].into();
        }
        content
    }

    /// Custom title bar: brand identity, dragging and window controls. The native window
    /// decorations are disabled so the desktop shell matches the design on every platform.
    fn title_bar(&self, skin: Skin) -> Element<'_, Message> {
        let logo = container(centered(Icon::new(Glyph::File, skin.on_accent).view(12.0)))
            .width(Length::Fixed(22.0))
            .height(Length::Fixed(22.0))
            .style(move |_| container::Style {
                background: Some(skin.accent.into()),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 6.0.into(),
                },
                ..container::Style::default()
            });

        let mut identity = row![logo, label("OFDBox Reader".to_owned(), 12.0, skin.text)]
            .spacing(9)
            .align_y(Alignment::Center);
        if !self.doc_name.is_empty() {
            identity = identity
                .push(label("|".to_owned(), 11.0, skin.text_faint))
                .push(label(short_title(&self.doc_name), 12.0, skin.text_muted));
        }

        let drag = mouse_area(
            container(identity)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding([0, 14])
                .align_y(Alignment::Center),
        )
        .on_press(Message::WindowDrag)
        .on_double_click(Message::WindowMaximize);

        let controls = row![
            window_control(skin, Glyph::Minus, 14.0, Message::WindowMinimize),
            window_control(skin, Glyph::Expand, 12.0, Message::WindowMaximize),
            window_control(skin, Glyph::Close, 14.0, Message::WindowClose),
        ]
        .align_y(Alignment::Center);

        container(
            row![drag, controls]
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(TITLEBAR_HEIGHT))
        .style(ui::chrome(skin))
        .into()
    }

    /// Primary command bar: document identity and actions on the left, page/zoom in the
    /// middle, view toggles on the right.
    fn command_bar(&self, skin: Skin) -> Element<'_, Message> {
        let total = self.page_sizes().len();
        let page_label = if total == 0 {
            "0 / 0".to_owned()
        } else {
            format!("{} / {}", self.current() + 1, total)
        };
        let zoom_label = format!("{:.0}%", self.display.zoom() * 100.0);

        let open = button(vcenter(
            row![
                Icon::new(Glyph::Folder, skin.on_accent).view(14.0),
                label("打开".to_owned(), 12.0, skin.on_accent),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ))
        .padding([0, 13])
        .height(Length::Fixed(32.0))
        .style(ui::primary_button(skin))
        .on_press(Message::OpenFile);

        // Canvas tools: selection and panning. Icon-only, compact, grouped like the page/zoom
        // clusters next to them.
        let tools = container(
            row![
                tool_button(
                    skin,
                    Glyph::Cursor,
                    self.tool == Tool::Select,
                    Message::SetTool(Tool::Select),
                ),
                tool_button(
                    skin,
                    Glyph::Hand,
                    self.tool == Tool::Hand,
                    Message::SetTool(Tool::Hand),
                ),
            ]
            .spacing(2)
            .align_y(Alignment::Center),
        )
        .padding([0, 3])
        .height(Length::Fixed(32.0))
        .align_y(Alignment::Center)
        .style(ui::group(skin));

        let left = row![
            open,
            icon_button(
                Glyph::Clock,
                skin.text_muted,
                16.0,
                32.0,
                ui::ghost_button(skin),
                Message::ToggleSidebar(SidebarTab::Recent),
            ),
            divider(skin, 22.0),
            tools,
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let page_nav = container(
            row![
                segment(skin, Glyph::ChevronLeft, 16.0, Message::PrevPage),
                container(label(page_label, 12.0, skin.text))
                    .width(Length::Fixed(76.0))
                    .height(Length::Fixed(28.0))
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center),
                segment(skin, Glyph::ChevronRight, 16.0, Message::NextPage),
            ]
            .spacing(2)
            .align_y(Alignment::Center),
        )
        .padding([0, 3])
        .height(Length::Fixed(32.0))
        .align_y(Alignment::Center)
        .style(ui::group(skin));

        let mode = pick_list(&ZOOM_MODES[..], Some(ZoomMode(self.mode())), |mode| {
            Message::SetMode(mode.0)
        })
        .width(Length::Fixed(76.0))
        .padding([6, 9])
        .text_size(11.5)
        .style(move |_theme, _status| pick_list::Style {
            text_color: skin.text,
            placeholder_color: skin.text_faint,
            handle_color: skin.text_faint,
            background: skin.surface.into(),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 6.0.into(),
            },
        })
        .menu_style(move |_theme| iced::overlay::menu::Style {
            background: skin.surface.into(),
            border: Border {
                color: skin.border,
                width: 1.0,
                radius: 10.0.into(),
            },
            text_color: skin.text,
            selected_text_color: skin.accent,
            selected_background: skin.accent_soft.into(),
            shadow: Shadow {
                color: Color::from_rgba(0.02, 0.04, 0.09, 0.18),
                offset: Vector::new(0.0, 8.0),
                blur_radius: 24.0,
            },
        });

        let zoom = container(
            row![
                mode,
                segment(skin, Glyph::Minus, 16.0, Message::ZoomOut),
                container(label(zoom_label, 12.0, skin.text))
                    .width(Length::Fixed(50.0))
                    .height(Length::Fixed(28.0))
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center),
                segment(skin, Glyph::Plus, 16.0, Message::ZoomIn),
                segment(
                    skin,
                    Glyph::Expand,
                    15.0,
                    Message::SetMode(DisplayMode::FitPage),
                ),
            ]
            .spacing(2)
            .align_y(Alignment::Center),
        )
        .padding([0, 3])
        .height(Length::Fixed(32.0))
        .align_y(Alignment::Center)
        .style(ui::group(skin));

        let center = row![page_nav, zoom].spacing(10).align_y(Alignment::Center);

        let continuous = row![
            label("连续".to_owned(), 11.0, skin.text_muted),
            container(toggler(self.continuous()).on_toggle(Message::ToggleContinuous))
                .height(Length::Fixed(20.0))
                .align_y(Alignment::Center),
        ]
        .spacing(7)
        .align_y(Alignment::Center);

        let backend = button(vcenter(
            row![
                dot(skin, skin.success, 6.0),
                label(self.render_mode.label().to_owned(), 10.0, skin.text_muted),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        ))
        .padding([0, 10])
        .height(Length::Fixed(24.0))
        .style(ui::chip_button(skin))
        .on_press(Message::ToggleRenderMode);

        let mut right = row![
            continuous,
            divider(skin, 20.0),
            icon_button(
                Glyph::Search,
                skin.text_muted,
                16.0,
                32.0,
                ui::ghost_button(skin),
                Message::ToggleSidebar(SidebarTab::Search),
            ),
            backend,
            icon_button(
                Glyph::Sliders,
                skin.text_muted,
                16.0,
                32.0,
                ui::ghost_button(skin),
                Message::ToggleSettings,
            ),
            icon_button(
                Glyph::Theme,
                skin.text_muted,
                16.0,
                32.0,
                ui::ghost_button(skin),
                Message::ToggleTheme,
            ),
        ];
        if self.display.page_count() > 0 {
            right = right
                .push(icon_button(
                    Glyph::Play,
                    skin.accent,
                    15.0,
                    32.0,
                    ui::ghost_button(skin),
                    Message::StartPresentation { from_start: false },
                ))
                .push(icon_button(
                    Glyph::PlayFirst,
                    skin.text_muted,
                    15.0,
                    32.0,
                    ui::ghost_button(skin),
                    Message::StartPresentation { from_start: true },
                ));
        }
        let right = right.spacing(6).align_y(Alignment::Center);

        container(
            row![
                container(left)
                    .width(Length::Fill)
                    .align_x(Alignment::Start),
                center,
                container(right).width(Length::Fill).align_x(Alignment::End),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(COMMAND_BAR_HEIGHT))
        .padding([0, 14])
        .align_y(Alignment::Center)
        .style(ui::chrome(skin))
        .into()
    }

    /// Narrow tool rail: one entry per side panel.
    fn rail(&self, skin: Skin) -> Element<'_, Message> {
        let mut items = column![].spacing(4).align_x(Alignment::Center);
        for tab in SidebarTab::ALL {
            let active = self.sidebar == Some(tab);
            let color = if active { skin.accent } else { skin.text_faint };
            items = items.push(
                button(centered(Icon::new(tab.icon(), color).view(18.0)))
                    .width(Length::Fixed(36.0))
                    .height(Length::Fixed(36.0))
                    .padding(0)
                    .style(ui::rail_button(skin, active))
                    .on_press(Message::ToggleSidebar(tab)),
            );
        }

        container(
            column![items, Space::new().height(Length::Fill)]
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding([10, 0]),
        )
        .width(Length::Fixed(RAIL_WIDTH))
        .height(Length::Fill)
        .style(ui::surface(skin, skin.rail))
        .into()
    }

    /// Side panel: title row plus the tab content.
    fn panel(&self, skin: Skin) -> Element<'_, Message> {
        let tab = self.sidebar.unwrap_or(SidebarTab::Thumbnails);
        let content: Element<'_, Message> = match tab {
            SidebarTab::Thumbnails => self.thumbnails_panel(skin),
            SidebarTab::Outline => self.outline_panel(),
            SidebarTab::Attachments => self.attachments_panel(),
            SidebarTab::Search => self.search_panel(),
            SidebarTab::Recent => self.recent_panel(),
        };
        let hint = match tab {
            SidebarTab::Thumbnails => format!("{} 页", self.page_sizes().len()),
            SidebarTab::Outline => format!("{} 项", self.outline.len()),
            SidebarTab::Attachments => format!("{} 个", self.attachments.len()),
            SidebarTab::Search => format!("{} 处", self.search_hits.len()),
            SidebarTab::Recent => format!("{} 项", self.recent.len()),
        };

        let header = row![
            label(tab.label().to_owned(), 13.0, skin.text),
            label(hint, 11.0, skin.text_faint),
            Space::new().width(Length::Fill),
            icon_button(
                Glyph::Close,
                skin.text_faint,
                14.0,
                26.0,
                ui::ghost_button(skin),
                Message::CloseSidebar,
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        container(
            column![
                container(header)
                    .width(Length::Fill)
                    .height(Length::Fixed(46.0))
                    .padding([0, 14])
                    .align_y(Alignment::Center),
                hairline(skin),
                container(content)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .padding([10, 12]),
            ]
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .width(Length::Fixed(SIDEBAR_WIDTH))
        .height(Length::Fill)
        .style(ui::surface(skin, skin.surface))
        .into()
    }

    /// Canvas column: the rendered pages plus either the welcome card or the floating pager.
    fn stage(&self, skin: Skin) -> Element<'_, Message> {
        let canvas_area = container(self.page_area())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(ui::surface(skin, skin.canvas));

        if self.page_sizes().is_empty() {
            return stack![
                canvas_area,
                container(self.welcome(skin))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .center(Length::Fill),
            ]
            .into();
        }

        if self.frame.placements.is_empty() && self.previews.is_empty() {
            return stack![
                canvas_area,
                container(text("正在渲染…").size(12).color(skin.text_faint))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .center(Length::Fill),
            ]
            .into();
        }

        stack![
            canvas_area,
            container(self.page_pill(skin))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::End)
                .padding(Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 18.0,
                    left: 0.0,
                }),
        ]
        .into()
    }

    /// Empty state: drop-in card with the primary action and the recent documents.
    fn welcome(&self, skin: Skin) -> Element<'_, Message> {
        let mark = container(Icon::new(Glyph::File, skin.on_accent).view(22.0))
            .center(Length::Fixed(44.0))
            .style(move |_| container::Style {
                background: Some(skin.accent.into()),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 12.0.into(),
                },
                ..container::Style::default()
            });

        let mut card = column![
            mark,
            text("打开一个文档开始").size(17).color(skin.text),
            text("支持 OFD 版式文档、PDF、DOCX、PPTX 与 Markdown")
                .size(11)
                .color(skin.text_faint),
            button(vcenter(text("打开文档").size(12).color(skin.on_accent)))
                .padding([0, 18])
                .height(Length::Fixed(34.0))
                .style(ui::primary_button(skin))
                .on_press(Message::OpenFile),
        ]
        .spacing(14)
        .align_x(Alignment::Center);

        if !self.recent.is_empty() {
            card = card.push(
                container(Space::new())
                    .width(Length::Fill)
                    .height(Length::Fixed(1.0))
                    .style(ui::hairline(skin)),
            );
            card = card.push(text("最近打开").size(11).color(skin.text_faint));
            for path in self.recent.iter().take(4) {
                card = card.push(
                    button(vcenter(
                        row![
                            Icon::new(Glyph::File, skin.text_faint).view(14.0),
                            label(file_name(path), 12.0, skin.text_muted),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    ))
                    .padding([0, 8])
                    .width(Length::Fixed(300.0))
                    .height(Length::Fixed(30.0))
                    .style(ui::ghost_button(skin))
                    .on_press(Message::OpenFileFrom(path.clone())),
                );
            }
        }

        container(card)
            .width(Length::Fixed(380.0))
            .padding([26, 28])
            .style(ui::floating(skin, 16.0))
            .into()
    }

    /// Floating pager drawn over the bottom of the canvas.
    fn page_pill(&self, skin: Skin) -> Element<'_, Message> {
        let page = format!("第 {} 页", self.current() + 1);
        let zoom = format!("{:.0}%", self.display.zoom() * 100.0);

        let bar = row![
            segment(skin, Glyph::ChevronLeft, 15.0, Message::PrevPage),
            container(label(page, 11.0, skin.text))
                .width(Length::Fixed(62.0))
                .height(Length::Fixed(28.0))
                .align_x(Alignment::Center)
                .align_y(Alignment::Center),
            segment(skin, Glyph::ChevronRight, 15.0, Message::NextPage),
            divider(skin, 18.0),
            segment(skin, Glyph::Minus, 14.0, Message::ZoomOut),
            container(label(zoom, 11.0, skin.text))
                .width(Length::Fixed(44.0))
                .height(Length::Fixed(28.0))
                .align_x(Alignment::Center)
                .align_y(Alignment::Center),
            segment(skin, Glyph::Plus, 14.0, Message::ZoomIn),
            divider(skin, 18.0),
            segment(
                skin,
                Glyph::Expand,
                13.0,
                Message::SetMode(DisplayMode::FitPage),
            ),
        ]
        .spacing(2)
        .align_y(Alignment::Center);

        container(bar)
            .padding([0, 8])
            .height(Length::Fixed(42.0))
            .align_y(Alignment::Center)
            .style(ui::floating(skin, 21.0))
            .into()
    }

    fn page_area(&self) -> Element<'_, Message> {
        let placements = if self.preview_only {
            Vec::new()
        } else {
            self.frame.placements.clone()
        };
        // The preview is only a first-paint placeholder for frames without tiles.
        //
        // Drawing it underneath the tiles produced a visible double image: the preview is a
        // half-viewport-resolution placeholder scaled onto the page slot, so any difference
        // between its fit and the tile placement shows up as blurred text at a slightly
        // different scale (barely visible when zoomed out, obvious when zoomed in).
        let preview = if self.no_preview || (!self.preview_only && !placements.is_empty()) {
            None
        } else {
            self.preview_image()
        };
        if placements.is_empty() && preview.is_none() {
            // Render a tiny shader even before any page exists: creating the primitive publishes
            // the shared wgpu context (iced's device) for the preview pipeline and warms up the
            // shader modules. The welcome card is layered on top by `stage`.
            return shader(PageScene {
                placements: Vec::new(),
                viewport_px: self.live_viewport_px(),
                pages: HashMap::new(),
                tile_targets: HashMap::new(),
                pipeline_tiles: false,
                overlays: Vec::new(),
                paper: Vec::new(),
                preview: None,
                dpr: self.dpr,
                session: self.session,
                render_mode: self.render_mode,
                tile_budget_bytes: self.memory.tile_cache_bytes(),
                image_cache_bytes: self.memory.image_cache_bytes() as usize,
                suspended: self.scrollbar_grab.is_some(),
            })
            .width(Length::Fixed(1.0))
            .height(Length::Fixed(1.0))
            .into();
        }

        shader(PageScene {
            placements,
            viewport_px: self.live_viewport_px(),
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
            overlays: if self.presenting {
                Vec::new()
            } else {
                self.overlay_quads_with_scrollbar()
            },
            paper: self.paper_quads(),
            preview,
            dpr: self.dpr,
            session: self.session,
            render_mode: self.render_mode,
            tile_budget_bytes: self.memory.tile_cache_bytes(),
            image_cache_bytes: self.memory.image_cache_bytes() as usize,
            suspended: self.scrollbar_grab.is_some(),
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn thumbnails_panel(&self, skin: Skin) -> Element<'_, Message> {
        if self.page_sizes().is_empty() {
            return text("打开文档后显示页面")
                .size(11)
                .color(skin.text_faint)
                .into();
        }

        // Two cards per row: 128px each plus the 8px gutter fills the 264px panel body.
        let count = self.page_sizes().len();
        let total_rows = self.thumbnail_rows();
        let visible = self.thumbnail_visible_rows();
        let first = visible.start.saturating_sub(THUMB_RENDER_BUFFER_ROWS);
        let last = (visible.end + THUMB_RENDER_BUFFER_ROWS).min(total_rows);

        // Only the rows around the scroll viewport are built; fixed-height spacers keep the
        // scrollbar proportional to the whole document without laying out every page.
        let mut grid = column![].spacing(0);
        if first > 0 {
            grid = grid.push(Space::new().height(Length::Fixed(first as f32 * THUMB_ROW_PITCH)));
        }
        for row_index in first..last {
            let mut line = row![]
                .spacing(8)
                .width(Length::Fill)
                .align_y(Alignment::Start);
            for slot in 0..2 {
                let index = row_index * 2 + slot;
                if index >= count {
                    break;
                }
                line = line.push(self.thumbnail_cell(skin, index));
            }
            grid = grid.push(line);
            grid = grid.push(Space::new().height(Length::Fixed(THUMB_ROW_GAP)));
        }
        if last < total_rows {
            grid = grid.push(
                Space::new().height(Length::Fixed((total_rows - last) as f32 * THUMB_ROW_PITCH)),
            );
        }

        let finished = self.thumbnails.len() + self.thumbnails_failed.len();
        let generating = finished < count || !self.thumbnails_inflight.is_empty();
        let content = scrollable(grid).height(Length::Fill).on_scroll(|viewport| {
            Message::ThumbnailsScrolled {
                offset_y: viewport.absolute_offset().y,
                viewport_height: viewport.bounds().height,
            }
        });
        if generating {
            column![
                text("正在生成缩略图…").size(11).color(skin.text_faint),
                content,
            ]
            .spacing(4)
            .height(Length::Fill)
            .into()
        } else {
            content.into()
        }
    }

    /// One page thumbnail: white paper card with the page number underneath.
    fn thumbnail_cell(&self, skin: Skin, page: usize) -> Element<'_, Message> {
        let active = page == self.current();
        let preview: Element<'_, Message> = match self.thumbnails.get(&page) {
            Some(handle) => image(handle.clone())
                .width(Length::Fixed(108.0))
                .height(Length::Fixed(150.0))
                .content_fit(ContentFit::Contain)
                .into(),
            None => container(text("…").size(11).color(skin.text_faint))
                .width(Length::Fill)
                .height(Length::Fill)
                .center(Length::Fill)
                .into(),
        };

        let card = container(preview)
            .width(Length::Fixed(120.0))
            .height(Length::Fixed(158.0))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(ui::thumbnail_card(skin, active));

        let cell = column![
            card,
            label(
                format!("第 {} 页", page + 1),
                10.0,
                if active { skin.accent } else { skin.text_faint },
            ),
        ]
        .spacing(6)
        .width(Length::Fixed(120.0))
        .align_x(Alignment::Center);

        button(cell)
            .padding(4)
            .width(Length::Fixed(128.0))
            .height(Length::Fixed(THUMB_ROW_HEIGHT))
            .style(move |_theme, status| button::Style {
                background: match status {
                    button::Status::Hovered | button::Status::Pressed => Some(skin.hover.into()),
                    _ => None,
                },
                text_color: skin.text,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 8.0.into(),
                },
                shadow: Shadow::default(),
                snap: true,
            })
            .on_press(Message::GoToPage(page))
            .into()
    }

    fn outline_panel(&self) -> Element<'_, Message> {
        if self.outline.is_empty() {
            return text("无大纲").size(12).into();
        }
        let mut flattened = Vec::new();
        flatten_outline(&self.outline, 0, &mut flattened);
        let mut list = column![].spacing(1);
        for (depth, title, page) in flattened {
            list = list.push(
                button(text(format!("{}{}", "    ".repeat(depth), title)).size(12))
                    .padding([4, 8])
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
        let mut list = column![].spacing(4);
        for attachment in &self.attachments {
            list = list.push(
                row![
                    text(attachment.name.clone()).size(12).width(Length::Fill),
                    button(text("打开").size(11))
                        .padding([3, 8])
                        .style(button::text)
                        .on_press(Message::OpenAttachment(attachment.id)),
                    button(text("保存").size(11))
                        .padding([3, 8])
                        .style(button::text)
                        .on_press(Message::SaveAttachment(attachment.id)),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            );
        }
        scrollable(list).height(Length::Fill).into()
    }

    fn recent_panel(&self) -> Element<'_, Message> {
        if self.recent.is_empty() {
            return text("还没有打开过文档").size(12).into();
        }
        let mut list = column![].spacing(1);
        for path in &self.recent {
            list = list.push(
                button(text(file_name(path)).size(12))
                    .padding([4, 8])
                    .width(Length::Fill)
                    .style(button::text)
                    .on_press(Message::OpenFileFrom(path.clone())),
            );
        }
        list = list.push(
            button(text("清空最近").size(11))
                .padding([4, 8])
                .style(button::text)
                .on_press(Message::ClearRecent),
        );
        scrollable(list).height(Length::Fill).into()
    }

    fn search_panel(&self) -> Element<'_, Message> {
        let input = text_input("关键字…", &self.search_query)
            .on_input(Message::SearchChanged)
            .on_submit(Message::SearchSubmit)
            .padding([6, 8])
            .size(12);
        if self.search_hits.is_empty() {
            return column![
                input,
                text(if self.search_query.is_empty() {
                    "输入关键字后回车"
                } else {
                    "无结果"
                })
                .size(11),
            ]
            .spacing(6)
            .into();
        }
        let mut list = column![input].spacing(2);
        for hit in &self.search_hits {
            list = list.push(
                button(text(format!("第 {} 页", hit.page + 1)).size(12))
                    .padding([4, 8])
                    .width(Length::Fill)
                    .style(button::text)
                    .on_press(Message::GoToPage(hit.page)),
            );
        }
        scrollable(list).height(Length::Fill).into()
    }

    fn status_bar(&self, skin: Skin) -> Element<'_, Message> {
        let mut left = row![].spacing(8).align_y(Alignment::Center);
        left = left.push(label(short_title(&self.doc_name), 11.0, skin.text_muted));
        left = left.push(dot(skin, skin.border, 3.0)).push(label(
            self.status.clone(),
            11.0,
            skin.text_faint,
        ));
        if let Some(ms) = self.last_parse_ms {
            left = left.push(dot(skin, skin.border, 3.0)).push(label(
                format!("解析 {ms} ms"),
                11.0,
                skin.text_faint,
            ));
        }

        let mut middle = row![].spacing(8).align_y(Alignment::Center);
        if let Some((width, height)) = self.page_mm {
            middle = middle.push(label(
                format!("{width:.0} × {height:.0} mm"),
                11.0,
                skin.text_faint,
            ));
            middle = middle.push(dot(skin, skin.border, 3.0));
        }
        middle = middle
            .push(label(format!("{} DPI", self.dpi()), 11.0, skin.text_faint))
            .push(dot(skin, skin.border, 3.0))
            .push(label(
                format!("{} 渲染", self.render_mode.label()),
                11.0,
                skin.text_faint,
            ))
            .push(dot(skin, skin.border, 3.0))
            .push(label(
                format!("压缩 {}", compact_label(self.compact_level)),
                11.0,
                skin.text_faint,
            ));

        let mut right = row![].spacing(8).align_y(Alignment::Center);
        if let Some(selected) = self.selected_text.as_ref() {
            right = right
                .push(label(
                    format!("已选 {} 字", selected.chars().count()),
                    11.0,
                    skin.accent,
                ))
                .push(dot(skin, skin.border, 3.0));
        }
        if !self.page_sizes().is_empty() {
            right = right
                .push(label(
                    format!("第 {} / {} 页", self.current() + 1, self.page_sizes().len()),
                    11.0,
                    skin.text_muted,
                ))
                .push(dot(skin, skin.border, 3.0));
        }
        right = right.push(label(
            format!("{:.0}%", self.display.zoom() * 100.0),
            11.0,
            skin.text_faint,
        ));

        container(
            row![
                left,
                Space::new().width(Length::Fill),
                middle,
                Space::new().width(Length::Fill),
                right,
            ]
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(STATUS_HEIGHT))
        .padding([0, 14])
        .align_y(Alignment::Center)
        .style(ui::chrome(skin))
        .into()
    }

    fn request_preview_for(
        &mut self,
        page: usize,
        priority: PreviewPriority,
        bump_generation: bool,
    ) {
        if self.page_sizes().is_empty() {
            return;
        }
        let Some(&(width_mm, height_mm)) = self.page_sizes().get(page) else {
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
        let viewport_width = self.viewport_px().0.max(1) as f64;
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
        if !self.pipeline_tiles || self.frame.placements.is_empty() {
            return;
        }
        if self.tile_dpi != Some(self.dpi()) {
            self.tile_dpi = Some(self.dpi());
            self.tile_generation = self.tile_generation.wrapping_add(1);
            self.tile_targets.clear();
            self.tile_inflight.clear();
        }
        if self.tile_targets.len() > 256 {
            let visible: std::collections::HashSet<TileKey> = self
                .frame
                .placements
                .iter()
                .map(|placement| placement.key)
                .collect();
            self.tile_targets.retain(|key, _| visible.contains(key));
        }
        for placement in &self.frame.placements {
            let key = placement.key;
            if self.tile_targets.contains_key(&key) || !self.tile_inflight.insert(key) {
                continue;
            }
            let priority = if key.page as usize == self.current() {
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
                    origin_px: (f64::from(key.col * TILE_PX), f64::from(key.row * TILE_PX)),
                    priority,
                    generation: self.tile_generation,
                },
                key,
            ));
        }
    }

    fn store_preview(&mut self, page: usize, data: PreviewData) {
        self.previews.insert(page, data);
        self.evict_previews();
        // Prefetch only the page right after the current one; chaining this request would render
        // previews for the whole document and retain hundreds of megabytes.
        let current = self.current();
        let next = current + 1;
        if self.memory.preview_pages > 0
            && page == current
            && next < self.page_sizes().len()
            && !self.previews.contains_key(&next)
            && self.preview_requested != Some(next)
        {
            self.request_preview_for(next, PreviewPriority::Low, false);
        }
    }

    fn preview_image(&self) -> Option<PreviewImage> {
        let data = self.previews.get(&self.current())?;
        let layout = &self.frame.layout;
        let slot = layout.slots.iter().find(|slot| slot.page == data.page)?;
        let dpr = f64::from(self.dpr.max(0.5));
        let viewport_width = self.viewport_px().0.max(1) as f64;
        let viewport_height = self.viewport_px().1.max(1) as f64;
        let x0 = (slot.left_px - self.scroll().0) * dpr;
        let y0 = (slot.top_px - self.scroll().1) * dpr;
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
                .page_sizes()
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

    fn selection_card(&self, skin: Skin) -> Element<'_, Message> {
        let Some(selected) = self.selected_text.as_ref() else {
            return Space::new().into();
        };
        let preview: String = selected.chars().take(160).collect();
        let card = container(
            column![
                text(format!("已选择 {} 个字符", selected.chars().count()))
                    .size(12)
                    .color(skin.text),
                text(preview).size(11).color(skin.text_muted),
                row![
                    button(vcenter(text("复制").size(12).color(skin.on_accent)))
                        .padding([0, 14])
                        .height(Length::Fixed(30.0))
                        .style(ui::primary_button(skin))
                        .on_press(Message::CopySelection),
                    button(vcenter(text("关闭").size(12).color(skin.text_muted)))
                        .padding([0, 14])
                        .height(Length::Fixed(30.0))
                        .style(ui::outline_button(skin))
                        .on_press(Message::CloseSelection),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(10)
            .width(Length::Fixed(340.0)),
        )
        .padding(16)
        .style(ui::floating(skin, 12.0));

        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::End)
            .align_y(Alignment::End)
            .padding(20)
            .into()
    }

    fn overlay_quads(&self) -> Vec<OverlayQuad> {
        let viewport_width = self.viewport_px().0.max(1) as f32;
        let viewport_height = self.viewport_px().1.max(1) as f32;
        let mut quads = Vec::new();
        let overlays = self
            .search_overlays
            .iter()
            .chain(self.selection_overlays.iter());
        for overlay in overlays {
            let Some(placement) = self
                .frame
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

    fn settings_overlay(&self, skin: Skin) -> Element<'_, Message> {
        let draft = self.settings_draft;
        let compact_value = if draft.compact_level == CompactLevel::Safe {
            "安全 · 默认".to_owned()
        } else {
            compact_label(draft.compact_level).to_owned()
        };
        let compact_helper = match draft.compact_level {
            CompactLevel::Off => "关闭压缩：兼容性最好，绘制最慢。",
            CompactLevel::Safe => "安全（默认）：合并相交图形，像素一致，兼容性最好。",
            CompactLevel::Balanced => "均衡：额外合并裁剪层，绘制更快。",
            CompactLevel::Aggressive => "激进：合并相邻文本，绘制最快。",
        };
        let compact_options = vec![
            (
                "关闭",
                Message::SetDraftCompact(CompactLevel::Off),
                draft.compact_level == CompactLevel::Off,
            ),
            (
                "安全",
                Message::SetDraftCompact(CompactLevel::Safe),
                draft.compact_level == CompactLevel::Safe,
            ),
            (
                "均衡",
                Message::SetDraftCompact(CompactLevel::Balanced),
                draft.compact_level == CompactLevel::Balanced,
            ),
            (
                "激进",
                Message::SetDraftCompact(CompactLevel::Aggressive),
                draft.compact_level == CompactLevel::Aggressive,
            ),
        ];
        let render_value = match draft.render_mode {
            RenderMode::Gpu => "GPU · 硬件加速",
            RenderMode::Cpu => "CPU · 软件渲染",
        };
        let render_options = vec![
            (
                "GPU 硬件渲染",
                Message::SetDraftRenderMode(RenderMode::Gpu),
                draft.render_mode == RenderMode::Gpu,
            ),
            (
                "CPU 软件渲染",
                Message::SetDraftRenderMode(RenderMode::Cpu),
                draft.render_mode == RenderMode::Cpu,
            ),
        ];
        let current_profile = draft.memory.profile();
        let memory_options = config::MemoryProfile::ALL
            .iter()
            .map(|profile| {
                (
                    profile.label(),
                    Message::SetDraftMemoryProfile(*profile),
                    current_profile == Some(*profile),
                )
            })
            .collect();
        let theme_options = vec![
            ("浅色", Message::SetDraftTheme(false), !draft.dark),
            ("深色", Message::SetDraftTheme(true), draft.dark),
        ];

        let mut memory_section = column![
            settings_label_row(
                skin,
                "内存策略",
                draft.memory_label(),
                Some(("自定义…", Message::ToggleCustomMemory)),
            ),
            settings_segments(skin, memory_options),
            text(draft.memory_helper())
                .size(10.5)
                .color(skin.text_faint),
        ]
        .spacing(7)
        .width(Length::Fill);
        if draft.custom_open {
            memory_section = memory_section.push(settings_custom_panel(skin, draft.memory));
        }

        let body = column![
            settings_section(
                skin,
                "压缩级别",
                compact_value,
                settings_segments(skin, compact_options),
                Some(compact_helper.to_owned()),
            ),
            hairline(skin),
            settings_section(
                skin,
                "渲染模式",
                render_value.to_owned(),
                settings_segments(skin, render_options),
                None,
            ),
            hairline(skin),
            memory_section,
            hairline(skin),
            settings_section(
                skin,
                "主题",
                if draft.dark { "深色" } else { "浅色" }.to_owned(),
                settings_segments(skin, theme_options),
                None,
            ),
        ]
        .spacing(14)
        .width(Length::Fill);

        let header = container(
            row![
                column![
                    text("偏好设置").size(15).color(skin.text),
                    text("渲染、内存与界面偏好").size(11).color(skin.text_faint),
                ]
                .spacing(3),
                Space::new().width(Length::Fill),
                icon_button(
                    Glyph::Close,
                    skin.text_muted,
                    16.0,
                    28.0,
                    ui::ghost_button(skin),
                    Message::ToggleSettings,
                ),
            ]
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .padding([0, 20])
        .height(Length::Fixed(64.0))
        .width(Length::Fill)
        .align_y(Alignment::Center);

        let footer = container(
            row![
                button(centered(label(
                    "恢复默认".to_owned(),
                    11.5,
                    skin.text_muted
                )))
                .padding([0, 10])
                .height(Length::Fixed(32.0))
                .style(ui::ghost_button(skin))
                .on_press(Message::ResetSettingsDraft),
                Space::new().width(Length::Fill),
                button(centered(label("取消".to_owned(), 11.5, skin.text_muted)))
                    .padding([0, 16])
                    .height(Length::Fixed(34.0))
                    .style(ui::outline_button(skin))
                    .on_press(Message::CancelSettings),
                button(centered(label(
                    "保存并应用".to_owned(),
                    11.5,
                    skin.on_accent
                )))
                .padding([0, 16])
                .height(Length::Fixed(34.0))
                .style(ui::primary_button(skin))
                .on_press(Message::SaveSettings),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .padding([0, 20])
        .height(Length::Fixed(64.0))
        .width(Length::Fill)
        .align_y(Alignment::Center);

        let card = container(column![
            header,
            hairline(skin),
            container(body).padding(Padding {
                top: 18.0,
                right: 20.0,
                bottom: 10.0,
                left: 20.0,
            }),
            hairline(skin),
            footer,
        ])
        .width(Length::Fixed(472.0))
        .style(ui::dialog(skin));

        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .center(Length::Fill)
            .style(ui::scrim(skin))
            .into()
    }

    fn font_overlay(&self, skin: Skin) -> Element<'_, Message> {
        let status = self
            .font_status
            .clone()
            .unwrap_or_else(|| "文档缺少字体，可加载本地字体文件后重新渲染。".to_owned());
        let card = container(
            column![
                text("缺少字体").size(16).color(skin.text),
                text(status).size(11).color(skin.text_muted),
                row![
                    button(vcenter(text("选择字体文件").size(12).color(skin.on_accent)))
                        .padding([0, 14])
                        .height(Length::Fixed(32.0))
                        .style(ui::primary_button(skin))
                        .on_press(Message::LoadFonts),
                    button(vcenter(text("忽略").size(12).color(skin.text_muted)))
                        .padding([0, 14])
                        .height(Length::Fixed(32.0))
                        .style(ui::outline_button(skin))
                        .on_press(Message::FontIgnore),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(12)
            .width(Length::Fixed(380.0)),
        )
        .padding(20)
        .style(ui::dialog(skin));
        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .center(Length::Fill)
            .style(ui::scrim(skin))
            .into()
    }

    fn password_overlay(&self, skin: Skin) -> Element<'_, Message> {
        let Some(prompt) = self.password.as_ref() else {
            return Space::new().into();
        };
        let card = container(
            column![
                text("加密文档").size(16).color(skin.text),
                text(prompt.message.clone()).size(11).color(skin.text_muted),
                text_input("密码", &prompt.input)
                    .secure(true)
                    .padding([6, 8])
                    .size(12)
                    .on_input(Message::PasswordInput)
                    .on_submit(Message::PasswordSubmit),
                row![
                    Space::new().width(Length::Fill),
                    button(vcenter(text("取消").size(12).color(skin.text_muted)))
                        .padding([0, 14])
                        .height(Length::Fixed(32.0))
                        .style(ui::outline_button(skin))
                        .on_press(Message::PasswordCancel),
                    button(vcenter(text("打开").size(12).color(skin.on_accent)))
                        .padding([0, 14])
                        .height(Length::Fixed(32.0))
                        .style(ui::primary_button(skin))
                        .on_press(Message::PasswordSubmit),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(12)
            .width(Length::Fixed(340.0)),
        )
        .padding(20)
        .style(ui::dialog(skin));

        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .center(Length::Fill)
            .style(ui::scrim(skin))
            .into()
    }
}

/// White-on-dark icon button used by the presentation HUD.
fn presentation_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        background: match status {
            button::Status::Hovered | button::Status::Pressed => {
                Some(Color::from_rgba(1.0, 1.0, 1.0, 0.14).into())
            }
            _ => None,
        },
        text_color: Color::WHITE,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Icon-only button with a fixed hit box.
fn icon_button<'a>(
    glyph: Glyph,
    color: Color,
    icon_size: f32,
    box_size: f32,
    style: impl Fn(&Theme, button::Status) -> button::Style + 'a,
    message: Message,
) -> Element<'a, Message> {
    button(centered(Icon::new(glyph, color).view(icon_size)))
        .width(Length::Fixed(box_size))
        .height(Length::Fixed(box_size))
        .padding(0)
        .style(style)
        .on_press(message)
        .into()
}

/// Window control in the custom title bar. Kept square so minimize/maximize/close sit
/// against the window edge like native caption buttons.
fn window_control<'a>(
    skin: Skin,
    glyph: Glyph,
    icon_size: f32,
    message: Message,
) -> Element<'a, Message> {
    button(centered(Icon::new(glyph, skin.text_muted).view(icon_size)))
        .width(Length::Fixed(44.0))
        .height(Length::Fixed(TITLEBAR_HEIGHT))
        .padding(0)
        .style(ui::ghost_button(skin))
        .on_press(message)
        .into()
}

/// Compact segment inside a bordered control group.
fn segment<'a>(skin: Skin, glyph: Glyph, size: f32, message: Message) -> Element<'a, Message> {
    button(centered(Icon::new(glyph, skin.text_muted).view(size)))
        .width(Length::Fixed(28.0))
        .height(Length::Fixed(28.0))
        .padding(0)
        .style(ui::segment_button(skin, false))
        .on_press(message)
        .into()
}

/// Tool toggle inside the command-bar tool group.
fn tool_button<'a>(
    skin: Skin,
    glyph: Glyph,
    active: bool,
    message: Message,
) -> Element<'a, Message> {
    button(centered(
        Icon::new(glyph, if active { skin.accent } else { skin.text_muted }).view(16.0),
    ))
    .width(Length::Fixed(28.0))
    .height(Length::Fixed(28.0))
    .padding(0)
    .style(ui::tool_button(skin, active))
    .on_press(message)
    .into()
}

/// Fill the parent and center the content on both axes (fixed-size buttons).
///
/// iced lays a button's content out from the top-left corner of its padded box, so any fixed
/// size button needs this wrapper before its label or icon is actually centered.
fn centered<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .center(Length::Fill)
        .into()
}

/// Center a button's content vertically **without** stretching it horizontally.
///
/// `centered` is wrong for buttons sized by their own content: a full-width child makes the
/// button grow to the whole bar. This variant only claims the padded height.
fn vcenter<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .height(Length::Fill)
        .align_y(Alignment::Center)
        .into()
}

/// Text label with a fixed line box.
///
/// Mixing a bare `text` with a fixed-size icon in a row centers the *layout boxes*, and a text
/// box carries the font's full ascent and descent, which makes the label look a pixel or two
/// high. Giving the label an explicit box and centering the glyphs inside it keeps icons and
/// text optically aligned.
fn label<'a>(content: String, size: f32, color: Color) -> Element<'a, Message> {
    text(content)
        .size(size)
        .color(color)
        .height(Length::Fixed(size * 1.5))
        .align_y(Alignment::Center)
        .into()
}

/// Small round dot used as a separator or a status light.
fn dot<'a>(_skin: Skin, color: Color, size: f32) -> Element<'a, Message> {
    container(Space::new())
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: (size / 2.0).into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// Vertical hairline used inside horizontal rows.
fn divider<'a>(skin: Skin, height: f32) -> Element<'a, Message> {
    ui::divider(skin, height)
}

/// One-pixel separator between the chrome rows.
fn hairline<'a>(skin: Skin) -> Element<'a, Message> {
    container(Space::new())
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(ui::hairline(skin))
        .into()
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

fn settings_group_style(skin: Skin) -> impl Fn(&Theme) -> iced::widget::container::Style + 'static {
    move |_| iced::widget::container::Style {
        text_color: Some(skin.text),
        background: Some(skin.surface_alt.into()),
        border: Border {
            color: skin.border_soft,
            width: 1.0,
            radius: 9.0.into(),
        },
        ..iced::widget::container::Style::default()
    }
}

fn settings_segment_style(
    skin: Skin,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style + 'static {
    move |_theme, status| button::Style {
        background: if active {
            Some(skin.surface.into())
        } else {
            match status {
                button::Status::Hovered | button::Status::Pressed => Some(skin.hover.into()),
                _ => None,
            }
        },
        text_color: if active { skin.text } else { skin.text_muted },
        border: Border {
            color: if active {
                skin.border_soft
            } else {
                Color::TRANSPARENT
            },
            width: if active { 1.0 } else { 0.0 },
            radius: 6.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

fn settings_custom_panel_style(
    skin: Skin,
) -> impl Fn(&Theme) -> iced::widget::container::Style + 'static {
    move |_| iced::widget::container::Style {
        text_color: Some(skin.text),
        background: Some(skin.surface_alt.into()),
        border: Border {
            color: skin.border_soft,
            width: 1.0,
            radius: 9.0.into(),
        },
        ..iced::widget::container::Style::default()
    }
}

fn settings_segments<'a>(
    skin: Skin,
    options: Vec<(&'a str, Message, bool)>,
) -> Element<'a, Message> {
    let mut segments = row![].spacing(4).align_y(Alignment::Center);
    for (caption, message, active) in options {
        segments = segments.push(
            button(centered(label(
                caption.to_owned(),
                11.5,
                if active { skin.text } else { skin.text_muted },
            )))
            .padding([0, 8])
            .height(Length::Fixed(28.0))
            .width(Length::Fill)
            .style(settings_segment_style(skin, active))
            .on_press(message),
        );
    }
    container(segments)
        .padding(4)
        .width(Length::Fill)
        .height(Length::Fixed(36.0))
        .style(settings_group_style(skin))
        .into()
}

fn settings_label_row<'a>(
    skin: Skin,
    caption: &'a str,
    value: String,
    link: Option<(&'a str, Message)>,
) -> Element<'a, Message> {
    let mut trailing = row![].spacing(10).align_y(Alignment::Center);
    trailing = trailing.push(text(value).size(11).color(skin.text_faint));
    if let Some((link_caption, message)) = link {
        trailing = trailing.push(
            button(text(link_caption).size(11).color(skin.accent))
                .padding(0)
                .style(ui::ghost_button(skin))
                .on_press(message),
        );
    }
    row![
        text(caption).size(11).color(skin.text_faint),
        Space::new().width(Length::Fill),
        trailing,
    ]
    .height(Length::Fixed(18.0))
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .into()
}

fn settings_section<'a>(
    skin: Skin,
    caption: &'a str,
    value: String,
    control: Element<'a, Message>,
    helper: Option<String>,
) -> Element<'a, Message> {
    let mut content = column![settings_label_row(skin, caption, value, None), control]
        .spacing(7)
        .width(Length::Fill);
    if let Some(helper) = helper {
        content = content.push(text(helper).size(10.5).color(skin.text_faint));
    }
    content.into()
}

fn settings_stepper_button<'a>(
    skin: Skin,
    caption: &'a str,
    message: Message,
) -> Element<'a, Message> {
    button(centered(label(caption.to_owned(), 13.0, skin.text_muted)))
        .padding(0)
        .width(Length::Fixed(24.0))
        .height(Length::Fixed(22.0))
        .style(ui::segment_button(skin, false))
        .on_press(message)
        .into()
}

fn settings_stepper_row(
    skin: Skin,
    field: config::MemoryField,
    memory: config::MemoryConfig,
) -> Element<'static, Message> {
    row![
        text(field.label()).size(11.5).color(skin.text_muted),
        Space::new().width(Length::Fill),
        settings_stepper_button(skin, "−", Message::AdjustDraftMemory(field, -1)),
        container(text(field.display(&memory)).size(11.5).color(skin.text))
            .width(Length::Fixed(70.0))
            .align_x(Alignment::Center),
        settings_stepper_button(skin, "+", Message::AdjustDraftMemory(field, 1)),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .into()
}

fn settings_custom_panel(skin: Skin, memory: config::MemoryConfig) -> Element<'static, Message> {
    let mut rows = column![].spacing(6);
    for field in config::MemoryField::ALL {
        rows = rows.push(settings_stepper_row(skin, field, memory));
    }
    container(
        column![
            rows,
            text("自定义值写入 config.ini；页面/图片缓存重启后生效")
                .size(10.0)
                .color(skin.text_faint),
        ]
        .spacing(8)
        .width(Length::Fill),
    )
    .padding([10, 12])
    .width(Length::Fill)
    .style(settings_custom_panel_style(skin))
    .into()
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

/// Elide a long document title from the middle so the extension stays readable.
fn short_title(name: &str) -> String {
    if name.is_empty() {
        return "未打开文档".to_owned();
    }
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= TITLE_CHARS {
        return name.to_owned();
    }
    let extension_start = chars.iter().rposition(|c| *c == '.').unwrap_or(chars.len());
    let extension: String = chars[extension_start..].iter().collect();
    let keep = TITLE_CHARS.saturating_sub(extension.chars().count() + 1);
    let head: String = chars[..keep.min(chars.len())].iter().collect();
    format!("{head}…{extension}")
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
    if app.presenting {
        return match key {
            Key::Named(Named::ArrowLeft)
            | Key::Named(Named::ArrowUp)
            | Key::Named(Named::PageUp)
            | Key::Named(Named::Backspace) => Some(Message::PrevPage),
            Key::Named(Named::ArrowRight)
            | Key::Named(Named::ArrowDown)
            | Key::Named(Named::PageDown)
            | Key::Named(Named::Space) => Some(Message::NextPage),
            Key::Named(Named::Home) => Some(Message::GoToPage(0)),
            Key::Named(Named::End) => {
                Some(Message::GoToPage(app.page_sizes().len().saturating_sub(1)))
            }
            Key::Named(Named::Escape) => Some(Message::ExitPresentation),
            _ => None,
        };
    }
    match key {
        Key::Named(Named::ArrowLeft) | Key::Named(Named::PageUp) => Some(Message::PrevPage),
        Key::Named(Named::ArrowRight) | Key::Named(Named::PageDown) | Key::Named(Named::Space) => {
            Some(Message::NextPage)
        }
        Key::Named(Named::Home) => Some(Message::GoToPage(0)),
        Key::Named(Named::End) => Some(Message::GoToPage(app.page_sizes().len().saturating_sub(1))),
        Key::Named(Named::Escape) => Some(Message::PasswordCancel),
        Key::Character(character) => match character {
            "+" | "=" => Some(Message::ZoomIn),
            "-" | "_" => Some(Message::ZoomOut),
            "0" => Some(Message::SetMode(DisplayMode::ActualSize)),
            "f" | "F" => Some(Message::SetMode(DisplayMode::FitWidth)),
            "p" | "P" => Some(Message::SetMode(DisplayMode::FitPage)),
            "c" | "C" => Some(Message::ToggleContinuous(!app.continuous())),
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

/// Pages whose previews are kept around `current` (inclusive range, clamped to the document).
fn preview_retain_range(current: usize, count: usize, radius: usize) -> Range<usize> {
    if count == 0 {
        return 0..0;
    }
    let current = current.min(count - 1);
    let start = current.saturating_sub(radius);
    let end = (current + radius + 1).min(count);
    start..end
}

/// Pages whose decoded scenes are kept: the ones drawn by the frame plus `radius` around the
/// current page.
fn scenes_to_keep(
    placement_pages: impl Iterator<Item = u32>,
    current: usize,
    count: usize,
    radius: u32,
) -> HashSet<u32> {
    let mut keep: HashSet<u32> = placement_pages.collect();
    if count > 0 {
        let current = (current.min(count - 1)) as u32;
        let last = (count - 1) as u32;
        let start = current.saturating_sub(radius);
        let end = current.saturating_add(radius).min(last);
        keep.extend(start..=end);
    }
    keep
}

/// Rows intersecting the scroll viewport, plus one row of slack.
fn thumbnail_visible_rows(scroll: f32, viewport_height: f32, total_rows: usize) -> Range<usize> {
    if total_rows == 0 {
        return 0..0;
    }
    let pitch = f64::from(THUMB_ROW_PITCH);
    let scroll = f64::from(scroll.max(0.0));
    let top = (scroll / pitch).floor() as usize;
    let bottom = ((scroll + f64::from(viewport_height.max(1.0))) / pitch).ceil() as usize;
    let start = top.min(total_rows - 1);
    let end = (bottom + 1).min(total_rows).max(start + 1);
    start..end
}

/// Pages that should stay cached/requested around the visible rows.
fn thumbnail_page_window(
    visible: Range<usize>,
    buffer_rows: usize,
    total_rows: usize,
    total_pages: usize,
) -> Range<usize> {
    let start_row = visible.start.saturating_sub(buffer_rows);
    let end_row = (visible.end + buffer_rows).min(total_rows);
    (start_row * 2).min(total_pages)..(end_row * 2).min(total_pages)
}

#[cfg(feature = "dhat-heap")]
#[global_allocator]
static DHAT_ALLOC: dhat::Alloc = dhat::Alloc;

#[cfg(feature = "alloc-trace")]
#[global_allocator]
static TRACE_ALLOC: alloc_trace::TrackingAlloc = alloc_trace::TrackingAlloc;

fn main() -> iced::Result {
    #[cfg(feature = "alloc-trace")]
    alloc_trace::start_reporter();
    #[cfg(feature = "dhat-heap")]
    let _dhat_profiler = dhat::Profiler::new_heap();
    install_logger();
    iced::application(App::new, App::update, App::view)
        .title("OFDBox Reader · iced")
        .decorations(false)
        .window_size(Size::new(1200.0, 860.0))
        .theme(App::theme)
        .subscription(App::subscription)
        .run()
}

#[cfg(test)]
mod tests {
    use super::{THUMB_ROW_PITCH, thumbnail_page_window, thumbnail_visible_rows};

    #[test]
    fn visible_rows_follow_the_scroll_offset() {
        let rows = thumbnail_visible_rows(0.0, 600.0, 500);
        assert_eq!(rows.start, 0);
        assert!(rows.end >= 4 && rows.end <= 6);

        let pitch = THUMB_ROW_PITCH;
        let rows = thumbnail_visible_rows(pitch * 100.0, 600.0, 500);
        assert_eq!(rows.start, 100);
        assert!(rows.end > 100);

        // The last page keeps at least one row even when scrolling past the content.
        let rows = thumbnail_visible_rows(pitch * 10_000.0, 600.0, 500);
        assert_eq!(rows, 499..500);
    }

    #[test]
    fn page_window_keeps_a_bounded_buffer_around_the_viewport() {
        let window = thumbnail_page_window(0..4, 8, 500, 1000);
        assert_eq!(window, 0..24);

        let window = thumbnail_page_window(100..104, 8, 500, 1000);
        assert_eq!(window, 184..224);

        // Late pages are clamped to the page count.
        let window = thumbnail_page_window(496..500, 8, 500, 1000);
        assert_eq!(window, 976..1000);
    }

    #[test]
    fn page_window_covers_pages_beyond_the_old_sixty_four_page_limit() {
        // Page 64 lives in row 32; a viewport around it must include row 32 and beyond.
        let window = thumbnail_page_window(30..36, 8, 500, 1000);
        assert!(window.start <= 48);
        assert!(window.end >= 88);
    }

    #[test]
    fn empty_document_has_no_visible_rows() {
        assert_eq!(thumbnail_visible_rows(0.0, 600.0, 0), 0..0);
        assert_eq!(thumbnail_page_window(0..0, 8, 0, 0), 0..0);
    }

    #[test]
    fn preview_retention_keeps_only_neighbours() {
        use super::preview_retain_range;

        assert_eq!(preview_retain_range(0, 100, 1), 0..2);
        assert_eq!(preview_retain_range(50, 100, 1), 49..52);
        assert_eq!(preview_retain_range(99, 100, 1), 98..100);
        assert_eq!(preview_retain_range(0, 0, 1), 0..0);
    }

    #[test]
    fn scene_retention_keeps_visible_pages_and_a_small_margin() {
        use super::scenes_to_keep;
        use std::collections::HashSet;

        let keep = scenes_to_keep([10, 11, 12].into_iter(), 11, 100, 1);
        assert_eq!(keep, HashSet::from([10, 11, 12]));

        let keep = scenes_to_keep([40].into_iter(), 10, 100, 1);
        assert!(keep.contains(&40));
        assert!(keep.contains(&9) && keep.contains(&10) && keep.contains(&11));
        assert!(!keep.contains(&12));
        assert_eq!(keep.len(), 4);

        // Late pages clamp to the document bounds.
        let keep = scenes_to_keep(std::iter::empty(), 99, 100, 1);
        assert_eq!(keep, HashSet::from([98, 99]));
    }

    #[test]
    fn long_document_windows_stay_small_and_cover_the_viewport() {
        let total_rows = 500;
        let total_pages = 1000;
        let visible = thumbnail_visible_rows(THUMB_ROW_PITCH * 440.0, 700.0, total_rows);
        let window = thumbnail_page_window(visible.clone(), 8, total_rows, total_pages);
        assert!(window.contains(&900));
        assert!(window.len() <= (visible.len() + 16) * 2);
        assert!(window.len() < 60);
    }
}
