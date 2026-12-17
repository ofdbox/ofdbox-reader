//! Background document thread.
//!
//! `ViewCore` owns a `DocumentSource` that is not `Send`, so it cannot move across threads.
//! This thread owns the `ViewCore`; the UI thread sends commands and receives plain,
//! `Send` results (`Arc<Scene>`, RGBA thumbnails, outline/attachment/search lists).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use ofdbox_folio::ir::{CompactLevel, Group, Page as IrPage, Scene, Size};
use ofdbox_folio::render::{RenderPlan, WgpuBackend, WgpuContext, WgpuTarget};
use ofdbox_reader_core::{
    AttachmentId, AttachmentInfo, OutlineItem, ReaderCacheOptions, SearchHitInfo, TextPosition,
    ThumbnailOptions,
};
use ofdbox_reader_view::{
    CpuRasterizer, OpenHints, PageOverlay, PagePreviewService, PreviewError, PreviewEvent,
    PreviewFitRequest, PreviewPriority, PreviewRequest, SourceFormat, TileKey, TileRequest,
    ViewCore, shared_image_budget,
};

/// Whether the thumbnails sidebar still wants `page` rendered.
pub fn thumbnail_is_needed(focus: &ThumbnailFocus, page: usize) -> bool {
    focus
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(&page)
}

/// A preview texture rendered on iced's device and handed to the UI thread.
#[derive(Clone)]
pub struct SharedTarget(pub Arc<WgpuTarget>);

impl std::fmt::Debug for SharedTarget {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SharedTarget")
    }
}

pub enum WorkerCommand {
    Open {
        path: PathBuf,
        password: Option<String>,
        page_cache_bytes: usize,
        image_cache_bytes: usize,
    },
    LoadPage {
        page: usize,
        generation: u64,
    },
    LoadOutline,
    LoadAttachments,
    LoadThumbnail {
        page: usize,
        max_dimension: u32,
    },
    Search(String),
    SaveAttachment {
        id: AttachmentId,
        path: PathBuf,
    },
    SetCompactLevel(CompactLevel),
    LoadFonts(Vec<(String, Vec<u8>)>),
    OpenAttachment {
        id: AttachmentId,
    },
    RequestPreview(PreviewFitRequest),
    CancelPreviews(u64),
    RequestTile(TileRequest, TileKey),
    HitTest {
        page: usize,
        x_mm: f64,
        y_mm: f64,
    },
    SelectTo {
        anchor: TextPosition,
        page: usize,
        x_mm: f64,
        y_mm: f64,
    },
}

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    Opened {
        count: usize,
        page_sizes: Vec<(f64, f64)>,
        missing_fonts: bool,
    },
    Page {
        index: usize,
        scene: Arc<Scene>,
        elapsed_ms: u128,
    },
    Outline(Vec<OutlineItem>),
    Attachments(Vec<AttachmentInfo>),
    Thumbnail {
        page: usize,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    /// A thumbnail request was dropped because the page is no longer near the viewport.
    ThumbnailSkipped {
        page: usize,
    },
    /// A thumbnail could not be rendered (pages that fail here are not retried).
    ThumbnailFailed {
        page: usize,
    },
    Search {
        hits: Vec<SearchHitInfo>,
        highlights: Vec<PageOverlay>,
    },
    Hit {
        position: Option<TextPosition>,
    },
    Selection {
        text: String,
        overlays: Vec<PageOverlay>,
    },
    PreviewFrame {
        request: u64,
        generation: u64,
        page: usize,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    PreviewTarget {
        request: u64,
        generation: u64,
        page: usize,
        width: u32,
        height: u32,
        origin_px: (f64, f64),
        dpi: f64,
        target: SharedTarget,
    },
    PreviewError {
        request: u64,
        message: String,
    },
    PreviewQueueFull,
    TileTarget {
        key: TileKey,
        width: u32,
        height: u32,
        dpi: f64,
        origin_px: (f64, f64),
        target: SharedTarget,
    },
    TileFailed {
        key: TileKey,
        message: String,
    },
    /// Render caches were dropped (compact level or fonts changed); reload pages.
    Invalidated,
    PasswordRequired,
    PasswordIncorrect,
    AttachmentSaved {
        name: String,
        path: PathBuf,
    },
    AttachmentOpened {
        name: String,
    },
    Error(String),
}

/// A preview service plus the device/target mode it runs in.
struct PreviewSetup {
    service: PagePreviewService,
    uses_targets: bool,
    context: Option<Arc<WgpuContext>>,
}

/// Creates the preview service, reusing iced's wgpu device when it has been published.
///
/// `allow_cpu` selects the CPU fallback when the shared device is unavailable; the
/// tile path requires GPU targets and passes `false`.
fn create_preview_service(allow_cpu: bool) -> Result<PreviewSetup, String> {
    let cpu = || {
        PagePreviewService::new_with_budget(shared_image_budget())
            .map(|service| PreviewSetup {
                service,
                uses_targets: false,
                context: None,
            })
            .map_err(|error| error.to_string())
    };
    if std::env::var_os("OFDBOX_PREVIEW_CPU").is_some() {
        return cpu();
    }
    let Some(context) = crate::page_view::shared_wgpu_context() else {
        return if allow_cpu {
            cpu()
        } else {
            Err("shared GPU context not ready".to_owned())
        };
    };
    match PagePreviewService::new_with_shared_context_and_budget(
        Arc::clone(&context),
        shared_image_budget(),
    ) {
        Ok(service) => Ok(PreviewSetup {
            service,
            uses_targets: true,
            context: Some(context),
        }),
        Err(error) => {
            if allow_cpu {
                log::warn!("preview: shared wgpu backend failed ({error}); falling back to CPU");
                cpu()
            } else {
                Err(error.to_string())
            }
        }
    }
}

/// Queues one tiny blank render so the renderer's first visible frame does not pay
/// the lazy device warm-up.
fn warm_up_preview(service: &mut PagePreviewService, context: &WgpuContext) -> Option<u64> {
    let scene = Scene {
        size: Size::new(1.0, 1.0),
        root: Group::default(),
        diagnostics: Vec::new(),
    };
    let plan = Arc::new(RenderPlan::from_scene(&scene));
    let target = WgpuTarget::from_pixels(context, 8, 8, 96.0).ok()?;
    service
        .request_fit_to_target(
            PreviewFitRequest {
                page: 0,
                width: 8,
                height: 8,
                priority: PreviewPriority::Low,
                generation: 0,
            },
            plan,
            Arc::new(target),
        )
        .ok()
}

/// Pages the thumbnails sidebar currently wants. The UI updates this before sending requests so
/// the worker can drop queued thumbnail work that scrolled out of view before rendering it.
pub type ThumbnailFocus = Arc<Mutex<HashSet<usize>>>;

/// Handle to the document worker.
pub struct WorkerHandle {
    commands: std::sync::mpsc::SyncSender<WorkerCommand>,
    latest_page_generation: Arc<std::sync::atomic::AtomicU64>,
}

impl WorkerHandle {
    /// Sends a command to the worker, ignoring a disconnected worker.
    ///
    /// The channel is bounded; blocking here applies backpressure to user actions such
    /// as opening a document instead of letting an unbounded queue grow.
    pub fn send(
        &self,
        command: WorkerCommand,
    ) -> Result<(), std::sync::mpsc::SendError<WorkerCommand>> {
        self.commands.send(command)
    }

    /// Queues a page load without blocking; when the bounded queue is full the request
    /// is dropped and the next viewport refresh retries it. Stale page loads are already
    /// filtered by generation, so dropping here only loses work that would be discarded.
    pub fn send_page(&self, command: WorkerCommand) {
        match self.commands.try_send(command) {
            Ok(()) | Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {}
            Err(std::sync::mpsc::TrySendError::Full(_)) => {}
        }
    }

    /// Marks every queued page load older than `generation` as stale.
    pub fn set_page_generation(&self, generation: u64) {
        self.latest_page_generation
            .store(generation, std::sync::atomic::Ordering::Release);
    }
}

/// Pending thumbnail requests; rendered one at a time only while the worker is idle so
/// they never sit in front of page or tile commands.
type PendingThumbnails = VecDeque<(usize, u32)>;

/// One parsed page waiting for its thumbnail to be rasterized off the document thread.
struct ThumbnailJob {
    page: usize,
    max_dimension: u32,
    content: Arc<IrPage>,
}

fn render_thumbnail_page(
    page: &IrPage,
    rasterizer: &mut CpuRasterizer,
    max_dimension: u32,
) -> Result<(u32, u32, Vec<u8>), String> {
    let size = page.display_size();
    let longest = size.width.max(size.height).max(1.0);
    let dpi = (f64::from(max_dimension) * 25.4 / longest)
        .min(ThumbnailOptions::default().max_dpi)
        .clamp(4.0, 300.0);
    let image = rasterizer
        .rasterize_page(page, dpi)
        .map_err(|error| error.to_string())?;
    Ok((image.width, image.height, image.data))
}

/// Spawns the thumbnail raster worker for one opened document. Page parsing stays on
/// the document thread, but the CPU rasterizer runs here so it overlaps with the next
/// page parse and with body/tile commands.
fn spawn_thumbnail_worker(
    thumbnail_focus: ThumbnailFocus,
) -> (SyncSender<ThumbnailJob>, Receiver<WorkerEvent>) {
    let (jobs, job_receiver) = std::sync::mpsc::sync_channel::<ThumbnailJob>(2);
    let (results, result_receiver) = std::sync::mpsc::channel::<WorkerEvent>();
    std::thread::Builder::new()
        .name("ofdbox-thumbnails".to_owned())
        .spawn(move || {
            // Kept across thumbnails so decoded images and glyphs are reused instead of
            // rebuilt for every page of the sidebar.
            let mut rasterizer = CpuRasterizer::with_shared_budget(shared_image_budget());
            while let Ok(job) = job_receiver.recv() {
                if !thumbnail_is_needed(&thumbnail_focus, job.page) {
                    if results
                        .send(WorkerEvent::ThumbnailSkipped { page: job.page })
                        .is_err()
                    {
                        break;
                    }
                    continue;
                }
                let event =
                    match render_thumbnail_page(&job.content, &mut rasterizer, job.max_dimension) {
                        Ok((width, height, rgba)) => WorkerEvent::Thumbnail {
                            page: job.page,
                            width,
                            height,
                            rgba,
                        },
                        Err(message) => {
                            log::warn!("thumbnail for page {} failed: {message}", job.page + 1);
                            WorkerEvent::ThumbnailFailed { page: job.page }
                        }
                    };
                if results.send(event).is_err() {
                    break;
                }
            }
        })
        .expect("failed to spawn thumbnail thread");
    (jobs, result_receiver)
}

pub fn spawn(
    mut events: iced::futures::channel::mpsc::Sender<WorkerEvent>,
    thumbnail_focus: ThumbnailFocus,
) -> WorkerHandle {
    // Bounded command queue: page loads are best-effort and critical commands apply
    // backpressure instead of growing without limit during fast scrolling.
    let (commands, receiver) = std::sync::mpsc::sync_channel(64);
    let latest_page_generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let worker_generation = Arc::clone(&latest_page_generation);
    std::thread::Builder::new()
        .name("ofdbox-document".to_owned())
        .spawn(move || {
            let mut core: Option<ViewCore> = None;
            let mut preview: Option<PagePreviewService> = None;
            let mut preview_uses_targets = false;
            let mut preview_context: Option<Arc<WgpuContext>> = None;
            // Shared-device renderer for `--pipeline-tiles`: renders the scene region directly,
            // exactly like the UI thread does (see the RequestTile branch).
            let mut tile_backend: Option<WgpuBackend> = None;
            // Warm-up request id whose preview events are swallowed (they are not UI frames).
            let mut warmup_request: Option<u64> = None;
            let latest_page_generation = worker_generation;
            let mut tile_keys: HashMap<u64, TileKey> = HashMap::new();
            // Page whose plan the idle prefetcher warms next; updated by page requests.
            let mut prefetch_focus: Option<usize> = None;
            // Set after opening: page 0 is parsed immediately instead of waiting for idle.
            let mut prefetch_initial = false;
            // Pages warmed since the document opened. The display core keeps only one
            // compacted plan, so `has_page_plan` cannot remember earlier prefetches: without
            // this set the idle prefetcher would alternate between two evicted pages forever.
            let mut prefetched: HashSet<usize> = HashSet::new();
            let mut last_activity = std::time::Instant::now();
            let mut pending_thumbnails: PendingThumbnails = PendingThumbnails::new();
            // The raster thread is replaced per opened document; dropping the sender lets the
            // previous thread finish its current job and exit, and dropping the result receiver
            // discards its late events so they cannot leak into the new document.
            let mut thumbnail_jobs: Option<SyncSender<ThumbnailJob>> = None;
            let mut thumbnail_results: Option<Receiver<WorkerEvent>> = None;
            loop {
                let command = match receiver.recv_timeout(std::time::Duration::from_millis(8)) {
                    Ok(command) => Some(command),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                };
                let idle = command.is_none();
                if let Some(command) = command {
                    last_activity = std::time::Instant::now();
                    match command {
                        WorkerCommand::Open {
                            path,
                            password,
                            page_cache_bytes,
                            image_cache_bytes,
                        } => {
                            let mut candidate = ViewCore::new();
                            let hints = open_hints(&path);
                            let opened = candidate.open_path_with_hints_and_cache(
                                &path,
                                password.as_deref(),
                                hints,
                                ReaderCacheOptions {
                                    page_bytes: page_cache_bytes,
                                    image_bytes: image_cache_bytes,
                                },
                            );
                            match opened {
                                Ok(count) => {
                                    let page_sizes = candidate.page_sizes().to_vec();
                                    let missing_fonts = candidate.session().has_missing_fonts();
                                    core = Some(candidate);
                                    preview = None;
                                    preview_uses_targets = false;
                                    preview_context = None;
                                    tile_backend = None;
                                    warmup_request = None;
                                    tile_keys.clear();
                                    pending_thumbnails.clear();
                                    let _ = thumbnail_jobs.take();
                                    let _ = thumbnail_results.take();
                                    let (jobs, results) =
                                        spawn_thumbnail_worker(Arc::clone(&thumbnail_focus));
                                    thumbnail_jobs = Some(jobs);
                                    thumbnail_results = Some(results);
                                    prefetched.clear();
                                    prefetch_focus = Some(0);
                                    prefetch_initial = true;
                                    let event = WorkerEvent::Opened {
                                        count,
                                        page_sizes,
                                        missing_fonts,
                                    };
                                    if events.try_send(event).is_err() {
                                        break;
                                    }
                                    // Start the render backend during the UI's opening transition,
                                    // but only once the shared device exists; otherwise keep the
                                    // lazy GPU path for the first request.
                                    let context_ready =
                                        std::env::var_os("OFDBOX_PREVIEW_CPU").is_some()
                                            || crate::page_view::shared_wgpu_context().is_some();
                                    if context_ready {
                                        match create_preview_service(true) {
                                            Ok(setup) => {
                                                preview_uses_targets = setup.uses_targets;
                                                preview_context = setup.context;
                                                let mut service = setup.service;
                                                if let Some(context) = preview_context.as_ref() {
                                                    warmup_request =
                                                        warm_up_preview(&mut service, context);
                                                }
                                                preview = Some(service);
                                            }
                                            Err(error) => {
                                                log::debug!("preview: deferred init ({error})");
                                                preview = None;
                                            }
                                        }
                                    }
                                }
                                Err(error) => {
                                    let event = if error.is_password_required() {
                                        WorkerEvent::PasswordRequired
                                    } else if error.is_password_incorrect() {
                                        WorkerEvent::PasswordIncorrect
                                    } else if error
                                        .to_string()
                                        .contains("unsupported document format")
                                    {
                                        WorkerEvent::Error("不支持的文件格式".to_owned())
                                    } else {
                                        WorkerEvent::Error(error.to_string())
                                    };
                                    if events.try_send(event).is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                        WorkerCommand::LoadPage { page: index, generation } => {
                            let Some(core) = core.as_mut() else {
                                continue;
                            };
                            if generation
                                < latest_page_generation
                                    .load(std::sync::atomic::Ordering::Acquire)
                            {
                                continue;
                            }
                            prefetch_focus = Some(index);
                            let started = Instant::now();
                            match core.scene(index) {
                                Ok(scene) => {
                                    if std::env::var_os("OFDBOX_MEM_DEBUG").is_some() {
                                        let (scenes, plans, pages) = core.debug_cache_counts();
                                        eprintln!(
                                            "[mem] worker page={index} scenes={scenes} plans={plans} page_cache={:?}",
                                            core.session().cache_stats(),
                                        );
                                        let _ = pages;
                                    }
                                    if generation
                                        < latest_page_generation
                                            .load(std::sync::atomic::Ordering::Acquire)
                                    {
                                        continue;
                                    }
                                    let event = WorkerEvent::Page {
                                        index,
                                        scene,
                                        elapsed_ms: started.elapsed().as_millis(),
                                    };
                                    if events.try_send(event).is_err() {
                                        break;
                                    }
                                }
                                Err(error) => {
                                    let _ = events
                                        .try_send(WorkerEvent::Error(format!("{error}")));
                                }
                            }
                        }
                        WorkerCommand::LoadOutline => {
                            let Some(core) = core.as_ref() else {
                                continue;
                            };
                            let outline = core.session().outline().to_vec();
                            let _ = events.try_send(WorkerEvent::Outline(outline));
                        }
                        WorkerCommand::LoadAttachments => {
                            let Some(core) = core.as_ref() else {
                                continue;
                            };
                            let attachments = core.session().attachments().to_vec();
                            let _ = events.try_send(WorkerEvent::Attachments(attachments));
                        }
                        WorkerCommand::LoadThumbnail {
                            page,
                            max_dimension,
                        } => {
                            // Fast scrolling queues more requests than the worker can render.
                            // Drop the ones that already scrolled out of the sidebar before
                            // doing any decoding work.
                            if !thumbnail_is_needed(&thumbnail_focus, page) {
                                if events
                                    .try_send(WorkerEvent::ThumbnailSkipped { page })
                                    .is_err()
                                {
                                    break;
                                }
                                continue;
                            }
                            if core.is_none() {
                                continue;
                            }
                            if !pending_thumbnails.iter().any(|(queued, _)| *queued == page) {
                                pending_thumbnails.push_back((page, max_dimension));
                            }
                        }
                        WorkerCommand::Search(query) => {
                            let Some(core) = core.as_mut() else {
                                continue;
                            };
                            match core.search_with_highlights(&query) {
                                Ok((hits, highlights)) => {
                                    let event = WorkerEvent::Search { hits, highlights };
                                    if events.try_send(event).is_err() {
                                        break;
                                    }
                                }
                                Err(error) => {
                                    let _ = events
                                        .try_send(WorkerEvent::Error(format!("{error}")));
                                }
                            }
                        }
                        WorkerCommand::SaveAttachment { id, path } => {
                            let Some(core) = core.as_mut() else {
                                continue;
                            };
                            match core.session_mut().attachment_bytes(id) {
                                Ok(bytes) => {
                                    match std::fs::write(&path, bytes) {
                                        Ok(()) => {
                                            let name = path
                                                .file_name()
                                                .map(|name| name.to_string_lossy().into_owned())
                                                .unwrap_or_default();
                                            let _ = events.try_send(
                                                WorkerEvent::AttachmentSaved { name, path },
                                            );
                                        }
                                        Err(error) => {
                                            let _ = events.try_send(WorkerEvent::Error(
                                                format!("failed to save attachment: {error}"),
                                            ));
                                        }
                                    }
                                }
                                Err(error) => {
                                    let _ = events
                                        .try_send(WorkerEvent::Error(format!("{error}")));
                                }
                            }
                        }
                        WorkerCommand::HitTest { page, x_mm, y_mm } => {
                            let Some(core) = core.as_mut() else {
                                continue;
                            };
                            match core.hit_test(page, x_mm, y_mm) {
                                Ok(position) => {
                                    let _ = events.try_send(WorkerEvent::Hit { position });
                                }
                                Err(error) => {
                                    let _ = events
                                        .try_send(WorkerEvent::Error(format!("{error}")));
                                }
                            }
                        }
                        WorkerCommand::SelectTo {
                            anchor,
                            page,
                            x_mm,
                            y_mm,
                        } => {
                            let Some(core) = core.as_mut() else {
                                continue;
                            };
                            let focus = match core.hit_test(page, x_mm, y_mm) {
                                Ok(Some(focus)) => focus,
                                Ok(None) => continue,
                                Err(error) => {
                                    let _ = events
                                        .try_send(WorkerEvent::Error(format!("{error}")));
                                    continue;
                                }
                            };
                            let text = core
                                .session_mut()
                                .selection_text_between(anchor, focus)
                                .unwrap_or_default();
                            match core.selection_highlights(anchor, focus) {
                                Ok(overlays) => {
                                    let _ = events
                                        .try_send(WorkerEvent::Selection { text, overlays });
                                }
                                Err(error) => {
                                    let _ = events
                                        .try_send(WorkerEvent::Error(format!("{error}")));
                                }
                            }
                        }
                        WorkerCommand::OpenAttachment { id } => {
                            let Some(core) = core.as_mut() else {
                                continue;
                            };
                            let bytes = match core.session_mut().attachment_bytes(id) {
                                Ok(bytes) => bytes,
                                Err(error) => {
                                    let _ = events
                                        .try_send(WorkerEvent::Error(format!("{error}")));
                                    continue;
                                }
                            };
                            let name = core
                                .session()
                                .attachments()
                                .iter()
                                .find(|attachment| attachment.id == id)
                                .map(|attachment| attachment.name.clone())
                                .unwrap_or_else(|| "attachment.bin".to_owned());
                            let path = std::env::temp_dir().join(&name);
                            if let Err(error) = std::fs::write(&path, bytes) {
                                let _ = events.try_send(WorkerEvent::Error(format!(
                                    "failed to write attachment: {error}"
                                )));
                                continue;
                            }
                            #[cfg(target_os = "windows")]
                            let spawned = std::process::Command::new("cmd")
                                .args(["/C", "start", "", &path.to_string_lossy()])
                                .spawn();
                            #[cfg(not(target_os = "windows"))]
                            let spawned = std::process::Command::new("xdg-open").arg(&path).spawn();
                            match spawned {
                                Ok(_) => {
                                    let _ = events
                                        .try_send(WorkerEvent::AttachmentOpened { name });
                                }
                                Err(error) => {
                                    let _ = events.try_send(WorkerEvent::Error(format!(
                                        "failed to open attachment: {error}"
                                    )));
                                }
                            }
                        }
                        WorkerCommand::SetCompactLevel(level) => {
                            let Some(core) = core.as_mut() else {
                                continue;
                            };
                            core.set_compact_level(level);
                            core.invalidate();
                            let _ = events.try_send(WorkerEvent::Invalidated);
                        }
                        WorkerCommand::RequestPreview(request) => {
                            prefetch_focus = Some(request.page);
                            if preview.is_none() {
                                // Reuse iced's wgpu device when the page pipeline has published
                                // it; otherwise (or when forced) render on the CPU backend.
                                let opened = if std::env::var_os("OFDBOX_PREVIEW_CPU").is_some() {
                                    log::info!("preview: CPU backend (forced)");
                                    PagePreviewService::new_with_budget(shared_image_budget())
                                } else {
                                    match crate::page_view::shared_wgpu_context() {
                                        Some(context) => {
                                            match PagePreviewService::new_with_shared_context_and_budget(Arc::clone(&context), shared_image_budget()) {
                                                Ok(service) => {
                                                    log::info!(
                                                        "preview: rendering on iced's shared wgpu device (zero-copy targets)"
                                                    );
                                                    preview_uses_targets = true;
                                                    preview_context = Some(context);
                                                    Ok(service)
                                                }
                                                Err(error) => {
                                                    log::warn!(
                                                        "preview: shared wgpu backend failed \
                                                         ({error}); falling back to CPU"
                                                    );
                                                    preview_uses_targets = false;
                                                    preview_context = None;
                                                    PagePreviewService::new_with_budget(shared_image_budget())
                                                }
                                            }
                                        }
                                        None => {
                                            log::info!(
                                                "preview: shared wgpu device not ready, using CPU"
                                            );
                                            preview_uses_targets = false;
                                            preview_context = None;
                                            PagePreviewService::new_with_budget(shared_image_budget())
                                        }
                                    }
                                };
                                match opened {
                                    Ok(service) => preview = Some(service),
                                    Err(error) => {
                                        let _ = events.try_send(WorkerEvent::PreviewError {
                                            request: 0,
                                            message: error.to_string(),
                                        });
                                        continue;
                                    }
                                }
                            }
                            let Some(service) = preview.as_mut() else {
                                continue;
                            };
                            let Some(plan) = core
                                .as_mut()
                                .and_then(|core| core.page_plan(request.page).ok())
                            else {
                                let _ = events.try_send(WorkerEvent::PreviewError {
                                    request: 0,
                                    message: "page plan unavailable".to_owned(),
                                });
                                continue;
                            };
                            let target = if preview_uses_targets {
                                // The target DPI must match folio's fit scale, otherwise the
                                // renderer has no scale to draw with.
                                let (width_mm, height_mm) = core
                                    .as_ref()
                                    .and_then(|core| core.page_sizes().get(request.page).copied())
                                    .unwrap_or((210.0, 297.0));
                                let dpi = (f64::from(request.width) / width_mm.max(1.0) * 25.4)
                                    .min(
                                        f64::from(request.height) / height_mm.max(1.0) * 25.4,
                                    )
                                    .max(0.01);
                                preview_context.as_ref().and_then(|context| {
                                    WgpuTarget::from_pixels(
                                        context.as_ref(),
                                        request.width,
                                        request.height,
                                        dpi,
                                    )
                                    .ok()
                                    .map(Arc::new)
                                })
                            } else {
                                None
                            };
                            let result = match target {
                                Some(target) => service.request_fit_to_target(request, plan, target),
                                None => {
                                    // CPU/RGBA fallback: render the page at the DPI that fills
                                    // the target with no margins.
                                    let dpi = core
                                        .as_ref()
                                        .and_then(|core| {
                                            core.page_sizes().get(request.page).copied()
                                        })
                                        .map(|(width_mm, _)| {
                                            f64::from(request.width) * 25.4 / width_mm.max(1.0)
                                        })
                                        .unwrap_or(96.0);
                                    service.request(PreviewRequest {
                                        page: request.page,
                                        width: request.width,
                                        height: request.height,
                                        dpi,
                                        origin_px: (0.0, 0.0),
                                        priority: request.priority,
                                        generation: request.generation,
                                    }, plan)
                                }
                            };
                            match result {
                                Ok(_) => {}
                                Err(PreviewError::QueueFull) => {
                                    let _ = events.try_send(WorkerEvent::PreviewQueueFull);
                                }
                                Err(PreviewError::Service(message)) => {
                                    let _ = events.try_send(WorkerEvent::PreviewError {
                                        request: 0,
                                        message,
                                    });
                                }
                            }
                        }
                        WorkerCommand::RequestTile(request, key) => {
                            prefetch_focus = Some(request.page);
                            if preview.is_none() {
                                if std::env::var_os("OFDBOX_PREVIEW_CPU").is_some() {
                                    let _ = events.try_send(WorkerEvent::TileFailed {
                                        key,
                                        message: "pipeline tiles need the shared GPU context"
                                            .to_owned(),
                                    });
                                    continue;
                                }
                                let Some(context) = crate::page_view::shared_wgpu_context() else {
                                    let _ = events.try_send(WorkerEvent::TileFailed {
                                        key,
                                        message: "shared GPU context not ready".to_owned(),
                                    });
                                    continue;
                                };
                                match PagePreviewService::new_with_shared_context_and_budget(Arc::clone(&context), shared_image_budget()) {
                                    Ok(service) => {
                                        preview = Some(service);
                                        preview_uses_targets = true;
                                        preview_context = Some(context);
                                    }
                                    Err(error) => {
                                        let _ = events.try_send(WorkerEvent::TileFailed {
                                            key,
                                            message: error.to_string(),
                                        });
                                        continue;
                                    }
                                }
                            }
                            let Some(scene) = core
                                .as_mut()
                                .and_then(|core| core.scene(request.page).ok())
                            else {
                                let _ = events.try_send(WorkerEvent::TileFailed {
                                    key,
                                    message: "page scene unavailable".to_owned(),
                                });
                                continue;
                            };
                            if tile_backend.is_none() {
                                let Some(context) = preview_context.clone() else {
                                    let _ = events.try_send(WorkerEvent::TileFailed {
                                        key,
                                        message: "pipeline tiles need the shared GPU context"
                                            .to_owned(),
                                    });
                                    continue;
                                };
                                match WgpuBackend::from_shared(Arc::clone(&context)) {
                                    Ok(backend) => tile_backend = Some(backend),
                                    Err(error) => {
                                        let _ =
                                            events.try_send(WorkerEvent::TileFailed {
                                                key,
                                                message: error.to_string(),
                                            });
                                        continue;
                                    }
                                }
                            }
                            let backend = tile_backend.as_mut().expect("tile backend");
                            let Some(context) = preview_context.clone() else {
                                let _ = events.try_send(WorkerEvent::TileFailed {
                                    key,
                                    message: "pipeline tiles need the shared GPU context".to_owned(),
                                });
                                continue;
                            };
                            let target = match WgpuTarget::from_pixels(
                                context.as_ref(),
                                request.width,
                                request.height,
                                request.dpi,
                            ) {
                                Ok(target) => Arc::new(target),
                                Err(error) => {
                                    let _ = events.try_send(WorkerEvent::TileFailed {
                                        key,
                                        message: error.to_string(),
                                    });
                                    continue;
                                }
                            };
                            // Render the scene region exactly like the UI thread: routing the tile
                            // through a `RenderPlan` applied a second page->pixel scale, so every
                            // tile came out slightly larger than the placement it is drawn into.
                            if let Err(error) =
                                backend.render_region(scene.as_ref(), &target, request.origin_px)
                            {
                                let _ = events.try_send(WorkerEvent::TileFailed {
                                    key,
                                    message: error.to_string(),
                                });
                                continue;
                            }
                            let _ = events.try_send(WorkerEvent::TileTarget {
                                key,
                                width: request.width,
                                height: request.height,
                                dpi: request.dpi,
                                origin_px: request.origin_px,
                                target: SharedTarget(target),
                            });
                        }
                        WorkerCommand::CancelPreviews(generation) => {
                            if let Some(service) = preview.as_mut() {
                                service.cancel_before(generation);
                            }
                        }
                        WorkerCommand::LoadFonts(fonts) => {
                            let Some(core) = core.as_mut() else {
                                continue;
                            };
                            if let Err(error) = core.session_mut().set_local_fonts(fonts) {
                                let _ =
                                    events.try_send(WorkerEvent::Error(format!("{error}")));
                                continue;
                            }
                            core.session_mut().clear_page_cache();
                            core.invalidate();
                            let _ = events.try_send(WorkerEvent::Invalidated);
                        }
                    }
                }
                let mut polled_any = false;
                if let Some(service) = preview.as_mut() {
                    while let Some(event) = service.poll() {
                        polled_any = true;
                        last_activity = std::time::Instant::now();
                        let event_request = match &event {
                            PreviewEvent::Frame { request, .. }
                            | PreviewEvent::Target { request, .. }
                            | PreviewEvent::Error { request, .. } => *request,
                        };
                        if warmup_request == Some(event_request) {
                            // The hidden warm-up render is not a UI frame.
                            warmup_request = None;
                            continue;
                        }
                        let message = match event {
                            PreviewEvent::Frame {
                                request,
                                generation,
                                page,
                                width,
                                height,
                                rgba,
                            } => WorkerEvent::PreviewFrame {
                                request,
                                generation,
                                page,
                                width,
                                height,
                                rgba,
                            },
                            PreviewEvent::Target {
                                request,
                                generation,
                                page,
                                width,
                                height,
                                origin_px,
                                dpi,
                                target,
                            } => {
                                if let Some(key) = tile_keys.remove(&request) {
                                    WorkerEvent::TileTarget {
                                        key,
                                        width,
                                        height,
                                        dpi,
                                        origin_px,
                                        target: SharedTarget(target),
                                    }
                                } else {
                                    WorkerEvent::PreviewTarget {
                                        request,
                                        generation,
                                        page,
                                        width,
                                        height,
                                        origin_px,
                                        dpi,
                                        target: SharedTarget(target),
                                    }
                                }
                            }
                            PreviewEvent::Error {
                                request, message, ..
                            } => {
                                if let Some(key) = tile_keys.remove(&request) {
                                    WorkerEvent::TileFailed { key, message }
                                } else {
                                    WorkerEvent::PreviewError { request, message }
                                }
                            }
                        };
                        if events.try_send(message).is_err() {
                            return;
                        }
                    }
                }
                if let Some(results) = thumbnail_results.as_ref() {
                    while let Ok(event) = results.try_recv() {
                        polled_any = true;
                        if events.try_send(event).is_err() {
                            return;
                        }
                    }
                }
                // Idle prefetch: page parsing dominates first-visit latency and must run on
                // this thread, so hide it behind reading time. After opening, page 0 is
                // parsed immediately (the UI is still transitioning); later pages start
                // only after a short idle period, one page per idle slice, so scrolling
                // commands are not queued behind a long chain of parses.
                if idle
                    && !polled_any
                    && tile_keys.is_empty()
                    && (prefetch_initial
                        || last_activity.elapsed() >= std::time::Duration::from_millis(250))
                    && let (Some(core), Some(focus)) = (core.as_mut(), prefetch_focus)
                {
                    if prefetch_initial
                        && (prefetched.contains(&focus) || core.has_page_plan(focus))
                    {
                        prefetch_initial = false;
                    }
                    // One page per idle slice keeps scrolling commands responsive.
                    if let Some(target) =
                        next_prefetch_target(core, focus, prefetch_initial, &prefetched)
                    {
                        prefetched.insert(target);
                        last_activity = std::time::Instant::now();
                        if core.prefetch(target).is_err() {
                            log::debug!("prefetch page {} failed", target + 1);
                        }
                        if target == focus {
                            prefetch_initial = false;
                        }
                    }
                }

                // Thumbnails: parse one page here when the queue is idle, then hand the CPU
                // rasterization to the thumbnail thread. That thread can overlap with the next
                // page parse, while document and tile commands still jump ahead of the queue.
                if idle
                    && !polled_any
                    && tile_keys.is_empty()
                    && pending_thumbnails.front().is_some_and(|_| {
                        last_activity.elapsed() >= std::time::Duration::from_millis(10)
                    })
                    && let Some(core) = core.as_mut()
                    && let Some((page, max_dimension)) = pending_thumbnails.pop_front()
                {
                    if !thumbnail_is_needed(&thumbnail_focus, page) {
                        if events
                            .try_send(WorkerEvent::ThumbnailSkipped { page })
                            .is_err()
                        {
                            break;
                        }
                        continue;
                    }
                    let Some(jobs) = thumbnail_jobs.as_ref() else {
                        continue;
                    };
                    let content = match core.page(page) {
                        Ok(content) => content,
                        Err(error) => {
                            log::warn!("thumbnail page {} parse failed: {error}", page + 1);
                            if events
                                .try_send(WorkerEvent::ThumbnailFailed { page })
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                    };
                    match jobs.try_send(ThumbnailJob {
                        page,
                        max_dimension,
                        content,
                    }) {
                        Ok(()) => {
                            last_activity = std::time::Instant::now();
                        }
                        Err(std::sync::mpsc::TrySendError::Full(job)) => {
                            pending_thumbnails.push_front((job.page, job.max_dimension));
                            last_activity = std::time::Instant::now();
                        }
                        Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                            log::warn!("thumbnail thread stopped");
                            if events
                                .try_send(WorkerEvent::ThumbnailFailed { page })
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            }
        })
        .expect("failed to spawn document thread");
    WorkerHandle {
        commands,
        latest_page_generation,
    }
}

/// Pages prefetched ahead of and behind the focus page.
const PREFETCH_RADIUS: usize = 2;

/// Picks the next page to prefetch: the focus page first when the document just
/// opened, then pages ahead (reading direction), then pages behind. `prefetched`
/// remembers pages already warmed because the display core itself caches one plan.
fn next_prefetch_target(
    core: &ViewCore,
    focus: usize,
    include_focus: bool,
    prefetched: &HashSet<usize>,
) -> Option<usize> {
    next_prefetch_index(core.page_count(), focus, include_focus, |index| {
        prefetched.contains(&index) || core.has_page_plan(index)
    })
}

fn next_prefetch_index(
    count: usize,
    focus: usize,
    include_focus: bool,
    warmed: impl Fn(usize) -> bool,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let focus = focus.min(count - 1);
    if include_focus && !warmed(focus) {
        return Some(focus);
    }
    for delta in 1..=PREFETCH_RADIUS {
        if let Some(ahead) = focus.checked_add(delta).filter(|index| *index < count)
            && !warmed(ahead)
        {
            return Some(ahead);
        }
    }
    for delta in 1..=PREFETCH_RADIUS {
        if let Some(behind) = focus.checked_sub(delta)
            && !warmed(behind)
        {
            return Some(behind);
        }
    }
    None
}

/// Format hints derived from the file name.
///
/// Markdown has no content signature, so the extension selects the adapter and the file's
/// directory becomes the base for relative image paths.
fn open_hints(path: &std::path::Path) -> OpenHints {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension == "md" || extension == "markdown" {
        OpenHints {
            format: Some(SourceFormat::Markdown),
            base_dir: path.parent().map(std::path::Path::to_path_buf),
        }
    } else {
        OpenHints::default()
    }
}

#[cfg(test)]
mod tests {
    use super::open_hints;
    use ofdbox_reader_view::SourceFormat;

    #[test]
    fn markdown_files_get_a_format_hint() {
        let hints = open_hints(std::path::Path::new("notes/readme.md"));
        assert_eq!(hints.format, Some(SourceFormat::Markdown));
        assert_eq!(
            hints.base_dir.as_deref(),
            Some(std::path::Path::new("notes"))
        );
        assert!(open_hints(std::path::Path::new("a.pdf")).format.is_none());
    }

    #[test]
    fn worker_skips_thumbnails_outside_the_focus() {
        use super::{ThumbnailFocus, WorkerCommand, WorkerEvent, spawn};
        use std::collections::HashSet;
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        let (sender, mut receiver) = iced::futures::channel::mpsc::channel(64);
        let focus: ThumbnailFocus = Arc::new(Mutex::new(HashSet::new()));
        let worker = spawn(sender, Arc::clone(&focus));
        worker
            .send(WorkerCommand::LoadThumbnail {
                page: 7,
                max_dimension: 200,
            })
            .expect("command");

        // Without a document and without focus, the request must be dropped before any work.
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Ok(event) = receiver.try_recv() {
                match event {
                    WorkerEvent::ThumbnailSkipped { page } => {
                        assert_eq!(page, 7);
                        return;
                    }
                    other => panic!("unexpected event: {other:?}"),
                }
            }
            assert!(Instant::now() < deadline, "no skip event received");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn prefetched_pages_are_not_selected_again() {
        use super::next_prefetch_index;
        use std::collections::HashSet;

        // The core keeps one compacted plan, so its `has_page_plan` alone used to
        // alternate between pages 2 and 3 forever after the idle prefetcher ran.
        let warmed: HashSet<usize> = [0, 2, 3].into();
        assert_eq!(
            next_prefetch_index(8, 1, false, |index| warmed.contains(&index)),
            None
        );
        assert_eq!(next_prefetch_index(8, 1, false, |_| false), Some(2));
        assert_eq!(next_prefetch_index(8, 0, true, |index| index == 0), Some(1));
    }

    #[test]
    fn thumbnail_focus_filters_stale_pages() {
        use super::{ThumbnailFocus, thumbnail_is_needed};
        use std::collections::HashSet;
        use std::sync::{Arc, Mutex};

        let focus: ThumbnailFocus = Arc::new(Mutex::new(HashSet::from([10, 11, 12])));
        assert!(thumbnail_is_needed(&focus, 11));
        assert!(!thumbnail_is_needed(&focus, 400));

        let empty: ThumbnailFocus = Arc::new(Mutex::new(HashSet::new()));
        assert!(!thumbnail_is_needed(&empty, 0));
    }
}
