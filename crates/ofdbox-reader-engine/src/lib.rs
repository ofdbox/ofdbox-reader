//! Native engine port.
//!
//! The Tauri shell needs the same document session the wasm port exposes, but with native
//! threads, system fonts and a byte transport that does not cross the JS bridge per tile.
//!
//! [`Engine`] owns the session and is deliberately `!Send` (the display core holds trait
//! objects for the rasterizer and the document source), so the shell never touches it
//! directly. [`EngineHandle`] moves the engine onto its own thread and exposes a `Send + Sync`
//! facade; Tauri can then manage it as state and call it from commands and from the
//! `ofdbox://` protocol handler. All calls are serialized by that thread, which is also what
//! keeps parsing and rasterization off the UI thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use ofdbox_reader_core::{AttachmentId, AttachmentInfo as CoreAttachmentInfo};
use ofdbox_reader_view::{BackendKind, CompactLevel, TileImage, TileKey, TileSource, encode_png};
use serde::{Deserialize, Serialize};

/// Default tile cache budget in MiB.
pub const DEFAULT_TILE_BUDGET_MB: usize = 64;

/// Document metadata handed to the UI.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocInfo {
    pub name: String,
    pub page_count: usize,
    /// Page sizes in millimetres.
    pub page_sizes_mm: Vec<(f64, f64)>,
    pub has_missing_fonts: bool,
    pub outline: Vec<OutlineItem>,
}

/// One outline entry, flattened with its depth.
#[derive(Clone, Debug, Serialize)]
pub struct OutlineItem {
    pub title: String,
    pub page: usize,
    pub depth: usize,
}

/// One embedded attachment of the open document.
#[derive(Clone, Debug, Serialize)]
pub struct AttachmentInfo {
    pub id: u64,
    pub name: String,
    pub format: Option<String>,
    pub size: u64,
}

fn attachment_infos(items: &[CoreAttachmentInfo]) -> Vec<AttachmentInfo> {
    items
        .iter()
        .map(|item| AttachmentInfo {
            id: item.id.get(),
            name: item.name.clone(),
            format: item.format.clone(),
            size: item.size,
        })
        .collect()
}

/// One search result page with highlight rectangles in page millimetres.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub page: usize,
    pub count: usize,
    /// `[x, y, width, height]` in millimetres.
    pub rects_mm: Vec<[f64; 4]>,
}

/// Cache counters for diagnostics and the status bar.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStats {
    pub pages: usize,
    pub tile_count: usize,
    pub tile_bytes: usize,
    pub generation: u64,
}

/// Engine error as a plain message plus a machine-readable code.
#[derive(Clone, Debug, Serialize)]
pub struct EngineError {
    pub code: &'static str,
    pub message: String,
}

impl EngineError {
    /// Build an error with a code the UI can branch on (`password`, `password-invalid`,
    /// `format`, `io`, `engine`).
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for EngineError {}

struct State {
    source: TileSource,
    fonts: Vec<(String, Arc<[u8]>)>,
    fallback: Option<Arc<[u8]>>,
    /// Scene compaction preset, applied to the next document and live changes.
    compact: CompactLevel,
    /// Rasterizer for the next document (`with_wgpu` when available).
    backend: BackendKind,
    /// Lowest tile generation this process has not handed out yet.
    ///
    /// A fresh source numbers its tiles from zero, so without this two documents produce
    /// identical tile URLs and the WebView's image cache answers the second with the first
    /// document's page. It starts at the clock, because tile responses are cached for a year
    /// and a restarted process would otherwise hand out a range a previous one had cached.
    next_generation: u64,
}

/// First tile generation of this process.
///
/// Milliseconds since the epoch keep one run of the app away from the URLs another run cached:
/// tile responses are served immutable for a year, and the WebView cache survives a restart.
fn clock_generation() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(1)
}
/// Name a document shows in the title bar.
///
/// The shell keeps a document opened through a content URI as a copy in its cache, named
/// hash-name so two sources cannot collide. That prefix is plumbing, so it is dropped here.
fn document_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document".to_owned());
    match name.split_once('-') {
        Some((prefix, rest))
            if !rest.is_empty()
                && prefix.len() == 16
                && prefix
                    .chars()
                    .all(|character| character.is_ascii_hexdigit()) =>
        {
            rest.to_owned()
        }
        _ => name,
    }
}
/// Build the rasterizer for a backend, falling back to the CPU path when wgpu is unavailable.
fn build_source(budget_bytes: usize, backend: BackendKind) -> TileSource {
    if backend == BackendKind::Wgpu {
        match TileSource::with_wgpu(budget_bytes) {
            Ok(source) => return source,
            Err(error) => eprintln!("[engine] wgpu backend unavailable, using CPU: {error}"),
        }
    }
    TileSource::new(budget_bytes)
}

/// The native engine: open a document, serve metadata and rasterized tiles.
///
/// Not `Send`: call it from [`EngineHandle`], which owns one on its thread.
pub struct Engine {
    state: Mutex<State>,
    budget_bytes: usize,
}

impl Engine {
    /// Create an engine with a tile cache budget in MiB.
    pub fn new(tile_budget_mb: Option<usize>) -> Self {
        let budget_bytes = tile_budget_mb.unwrap_or(DEFAULT_TILE_BUDGET_MB).max(8) * 1024 * 1024;
        Self {
            state: Mutex::new(State {
                source: TileSource::new(budget_bytes),
                fonts: Vec::new(),
                fallback: None,
                compact: CompactLevel::Safe,
                backend: BackendKind::Cpu,
                next_generation: clock_generation(),
            }),
            budget_bytes,
        }
    }

    /// Scene compaction preset: clears the tile cache and bumps the generation, because the
    /// scene the tiles are rasterized from changes.
    pub fn set_compact_level(&self, level: CompactLevel) -> u64 {
        let mut state = self.state.lock().expect("engine state");
        state.compact = level;
        state.source.set_compact_level(level);
        let generation = state.source.core().generation() + 1;
        state.source.set_generation(generation);
        generation
    }

    /// Rasterizer for the *next* document: switching backend rebuilds the source, so it needs a
    /// reopen (the shell keeps the path or bytes).
    pub fn set_backend(&self, backend: BackendKind) {
        let mut state = self.state.lock().expect("engine state");
        state.backend = backend;
    }

    /// Backend in use (`cpu` | `gpu`).
    pub fn backend(&self) -> &'static str {
        match self.state.lock().expect("engine state").backend {
            BackendKind::Cpu => "cpu",
            BackendKind::Wgpu => "gpu",
        }
    }

    /// Compaction preset in use.
    pub fn compact_level(&self) -> CompactLevel {
        self.state.lock().expect("engine state").compact
    }

    /// Register local faces for documents whose fonts are neither embedded nor resolvable.
    ///
    /// Applied on the next `open`, because DOCX/PPTX/Markdown layout happens at open time. The face
    /// whose file name contains "song" becomes the fallback.
    pub fn set_fonts(&self, fonts: Vec<(String, Vec<u8>)>) {
        let mut state = self.state.lock().expect("engine state");
        state.fonts = fonts
            .into_iter()
            .map(|(name, bytes)| (name, Arc::from(bytes)))
            .collect();
        state.fallback = state
            .fonts
            .iter()
            .find(|(name, _)| name.to_ascii_lowercase().contains("song"))
            .map(|(_, bytes)| Arc::clone(bytes))
            .or_else(|| state.fonts.first().map(|(_, bytes)| Arc::clone(bytes)));
    }

    /// Open a document from bytes.
    pub fn open_bytes(
        &self,
        name: &str,
        bytes: Vec<u8>,
        password: Option<String>,
    ) -> Result<DocInfo, EngineError> {
        let mut state = self.state.lock().expect("engine state");
        let hints = if is_markdown(name) {
            ofdbox_reader_view::OpenHints {
                format: Some(ofdbox_reader_view::SourceFormat::Markdown),
                base_dir: None,
            }
        } else {
            ofdbox_reader_view::OpenHints::default()
        };
        let fonts = state.fonts.clone();
        let fallback = state.fallback.clone();
        // A new document gets a fresh rasterizer for the selected backend and the compaction
        // preset from the settings dialog.
        let backend = state.backend;
        let compact = state.compact;
        // The source is about to be replaced; its generation is the last one on screen.
        let previous_generation = state.source.core().generation();
        let source = build_source(self.budget_bytes, backend);
        if source.backend() != backend {
            eprintln!(
                "[engine] requested {backend:?} backend unavailable; using {:?}",
                source.backend()
            );
            state.backend = source.backend();
        }
        state.source = source;
        state.source.set_compact_level(compact);
        let count = state
            .source
            .open_bytes_with_hints_and_fonts(bytes, password.as_deref(), hints, fonts, fallback)
            .map_err(open_error)?;
        // Hand the new document a generation above every one this process has used. Taking the
        // old source's value covers the bumps a document makes for itself (compaction, fonts),
        // so the new one can never repeat a URL that is still cached.
        let generation = previous_generation.max(state.next_generation);
        state.next_generation = generation.saturating_add(1);
        state.source.set_generation(generation);
        Ok(doc_info(&state.source, name, count))
    }

    /// Open a document from disk without copying it into a JS buffer.
    pub fn open_path(&self, path: &Path, password: Option<String>) -> Result<DocInfo, EngineError> {
        let name = document_name(path);
        let bytes =
            std::fs::read(path).map_err(|error| EngineError::new("io", error.to_string()))?;
        self.open_bytes(&name, bytes, password)
    }

    /// Current content generation; tiles from an older generation must be discarded.
    pub fn generation(&self) -> u64 {
        self.state
            .lock()
            .expect("engine state")
            .source
            .core()
            .generation()
    }

    /// PNG of one tile, or `None` when the key is out of range or stale.
    pub fn tile_png(
        &self,
        page: u32,
        dpi: u32,
        col: u32,
        row: u32,
        generation: u64,
    ) -> Result<Option<Vec<u8>>, EngineError> {
        let mut state = self.state.lock().expect("engine state");
        let key = TileKey::new(page as usize, dpi, col, row);
        state
            .source
            .tile_png(key, generation)
            .map_err(|error| EngineError::new("engine", error.to_string()))
    }

    /// Raw RGBA8 pixels of one tile, or `None` when the key is out of range or stale.
    ///
    /// The shell can serve these directly and skip the PNG encode plus the WebView's decode.
    pub fn tile_rgba(
        &self,
        page: u32,
        dpi: u32,
        col: u32,
        row: u32,
        generation: u64,
    ) -> Result<Option<TileImage>, EngineError> {
        let mut state = self.state.lock().expect("engine state");
        let key = TileKey::new(page as usize, dpi, col, row);
        state
            .source
            .tile_rgba(key, generation)
            .map(|image| image.as_deref().cloned())
            .map_err(|error| EngineError::new("engine", error.to_string()))
    }

    pub fn thumbnail_png(&self, page: usize, max_dimension: u32) -> Result<Vec<u8>, EngineError> {
        let mut state = self.state.lock().expect("engine state");
        let image: TileImage = state
            .source
            .thumbnail(page, max_dimension)
            .map_err(|error| EngineError::new("engine", error.to_string()))?;
        encode_png(&image).map_err(|error| EngineError::new("engine", error.to_string()))
    }

    /// Search, grouped per page with highlight rectangles in page millimetres.
    pub fn search(&self, query: &str) -> Result<Vec<SearchHit>, EngineError> {
        let mut state = self.state.lock().expect("engine state");
        let (_, overlays) = state
            .source
            .core_mut()
            .search_with_highlights(query)
            .map_err(|error| EngineError::new("engine", error.to_string()))?;
        let mut pages: Vec<SearchHit> = Vec::new();
        for overlay in overlays {
            let rects: Vec<[f64; 4]> = overlay
                .rects
                .iter()
                .map(|rect| [rect.x, rect.y, rect.width, rect.height])
                .collect();
            match pages.last_mut() {
                Some(hit) if hit.page == overlay.page => {
                    hit.count += rects.len();
                    hit.rects_mm.extend(rects);
                }
                _ => pages.push(SearchHit {
                    page: overlay.page,
                    count: rects.len(),
                    rects_mm: rects,
                }),
            }
        }
        Ok(pages)
    }

    /// Document outline, flattened with depth.
    pub fn outline(&self) -> Vec<OutlineItem> {
        let state = self.state.lock().expect("engine state");
        let mut out = Vec::new();
        flatten_outline(state.source.core().session().outline(), 0, &mut out);
        out
    }

    /// Embedded attachments of the open document.
    pub fn attachments(&self) -> Vec<AttachmentInfo> {
        let state = self.state.lock().expect("engine state");
        attachment_infos(state.source.core().session().attachments())
    }

    /// Read one attachment's content.
    pub fn attachment_bytes(&self, id: u64) -> Result<Vec<u8>, EngineError> {
        let mut state = self.state.lock().expect("engine state");
        state
            .source
            .core_mut()
            .session_mut()
            .attachment_bytes(AttachmentId::new(id))
            .map_err(|error| EngineError::new("engine", error.to_string()))
    }

    /// Text position at a page point (millimetres), for text selection.
    pub fn hit_test(&self, page: usize, x: f64, y: f64) -> Result<Option<TextPos>, EngineError> {
        let mut state = self.state.lock().expect("engine state");
        let position = state
            .source
            .hit_test(page, x, y)
            .map_err(|error| EngineError::new("engine", error.to_string()))?;
        Ok(position.map(|position| TextPos {
            page: position.page,
            item: position.item,
            char_offset: position.char_offset,
        }))
    }

    /// Selected text and its highlight rectangles between two positions.
    pub fn selection(&self, anchor: TextPos, focus: TextPos) -> Result<SelectionInfo, EngineError> {
        let mut state = self.state.lock().expect("engine state");
        let result = state
            .source
            .selection(
                ofdbox_reader_view::TextPosition {
                    page: anchor.page,
                    item: anchor.item,
                    char_offset: anchor.char_offset,
                },
                ofdbox_reader_view::TextPosition {
                    page: focus.page,
                    item: focus.item,
                    char_offset: focus.char_offset,
                },
            )
            .map_err(|error| EngineError::new("engine", error.to_string()))?;
        Ok(SelectionInfo {
            text: result.text,
            rects: result
                .rects
                .into_iter()
                .map(|(page, rects)| PageRects { page, rects })
                .collect(),
        })
    }

    /// Search one page and emit its hits, page by page, until the scan ends or `emit` stops it.
    ///
    /// A full scan parses every page (tens of milliseconds each), so a 1600-page document takes
    /// tens of seconds; streaming lets the UI list results immediately.
    pub fn search_stream(
        &self,
        query: &str,
        cancel: &AtomicBool,
        epoch: u64,
        latest: &std::sync::atomic::AtomicU64,
        mut emit: impl FnMut(SearchBatch) -> bool,
    ) -> Result<(), EngineError> {
        cancel.store(false, Ordering::Relaxed);
        let mut state = self.state.lock().expect("engine state");
        let page_count = state.source.core().page_sizes().len();
        for page in 0..page_count {
            if cancel.load(Ordering::Relaxed) || epoch < latest.load(Ordering::Relaxed) {
                break;
            }
            let hits = state
                .source
                .search_page(page, query)
                .map_err(|error| EngineError::new("engine", error.to_string()))?;
            if hits.is_empty() {
                continue;
            }
            let mut rects: Vec<[f64; 4]> = Vec::new();
            for hit in &hits {
                let (anchor, focus) = ofdbox_reader_view::search_hit_positions(hit);
                if let Ok(pages) = state
                    .source
                    .core_mut()
                    .session_mut()
                    .selection_rects_between(anchor, focus)
                {
                    for (_, page_rects) in pages {
                        rects.extend(
                            page_rects
                                .into_iter()
                                .map(|rect| [rect.x, rect.y, rect.width, rect.height]),
                        );
                    }
                }
            }
            let batch = SearchBatch {
                page,
                page_count,
                hits: vec![SearchHit {
                    page,
                    count: hits.len(),
                    rects_mm: rects,
                }],
            };
            if !emit(batch) {
                break;
            }
        }
        Ok(())
    }

    /// Cache counters.
    pub fn stats(&self) -> EngineStats {
        let state = self.state.lock().expect("engine state");
        EngineStats {
            pages: state.source.core().page_sizes().len(),
            tile_count: state.source.cache().len(),
            tile_bytes: state.source.cache().bytes(),
            generation: state.source.core().generation(),
        }
    }

    /// Names of the fonts that built pages reported as missing.
    pub fn missing_fonts(&self) -> Vec<String> {
        let state = self.state.lock().expect("engine state");
        state.source.core().missing_fonts().to_vec()
    }

    /// Release the document; the fonts stay registered for the next open.
    pub fn close(&self) {
        let mut state = self.state.lock().expect("engine state");
        state.source = TileSource::new(self.budget_bytes);
    }
}

// ---------------------------------------------------------------- thread facade

enum Request {
    Open {
        name: String,
        bytes: Vec<u8>,
        password: Option<String>,
        reply: Sender<Result<DocInfo, EngineError>>,
    },
    OpenPath {
        path: PathBuf,
        password: Option<String>,
        reply: Sender<Result<DocInfo, EngineError>>,
    },
    Tile {
        page: u32,
        dpi: u32,
        col: u32,
        row: u32,
        generation: u64,
        reply: Sender<Result<Option<Vec<u8>>, EngineError>>,
    },
    TileRgba {
        page: u32,
        dpi: u32,
        col: u32,
        row: u32,
        generation: u64,
        reply: Sender<Result<Option<TileImage>, EngineError>>,
    },
    Thumbnail {
        page: usize,
        width: u32,
        reply: Sender<Result<Vec<u8>, EngineError>>,
    },
    Search {
        query: String,
        reply: Sender<Result<Vec<SearchHit>, EngineError>>,
    },
    Outline {
        reply: Sender<Vec<OutlineItem>>,
    },
    Attachments {
        reply: Sender<Vec<AttachmentInfo>>,
    },
    AttachmentBytes {
        id: u64,
        reply: Sender<Result<Vec<u8>, EngineError>>,
    },
    Stats {
        reply: Sender<EngineStats>,
    },
    Generation {
        reply: Sender<u64>,
    },
    MissingFonts {
        reply: Sender<Vec<String>>,
    },
    SetFonts {
        fonts: Vec<(String, Vec<u8>)>,
    },
    SetCompactLevel {
        level: CompactLevel,
        reply: Sender<u64>,
    },
    SetBackend {
        backend: BackendKind,
        reply: Sender<Result<String, EngineError>>,
    },
    RenderOptions {
        reply: Sender<RenderOptionsInfo>,
    },
    HitTest {
        page: usize,
        x: f64,
        y: f64,
        reply: Sender<Result<Option<TextPos>, EngineError>>,
    },
    Selection {
        anchor: TextPos,
        focus: TextPos,
        reply: Sender<Result<SelectionInfo, EngineError>>,
    },
    SearchStream {
        query: String,
        epoch: u64,
        emit: Box<dyn FnMut(SearchBatch) -> bool + Send>,
        reply: Sender<Result<(), EngineError>>,
    },
    Close,
    Shutdown,
}

/// Current render settings, reported to the UI.
#[derive(Clone, Debug, Serialize)]
pub struct RenderOptionsInfo {
    pub compact: &'static str,
    pub backend: &'static str,
}

/// Text position used by hit testing and selection.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextPos {
    pub page: usize,
    pub item: u32,
    pub char_offset: u32,
}

/// Rectangles of a selection on one page, in page millimetres.
#[derive(Clone, Debug, Serialize)]
pub struct PageRects {
    pub page: usize,
    /// `[x, y, width, height]`
    pub rects: Vec<[f64; 4]>,
}

/// Selection text plus the rectangles to highlight.
#[derive(Clone, Debug, Serialize)]
pub struct SelectionInfo {
    pub text: String,
    pub rects: Vec<PageRects>,
}

/// One page of a streaming search.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchBatch {
    pub page: usize,
    pub page_count: usize,
    pub hits: Vec<SearchHit>,
}

impl RenderOptionsInfo {
    fn new(compact: CompactLevel, backend: &'static str) -> Self {
        Self {
            compact: match compact {
                CompactLevel::Off => "off",
                CompactLevel::Safe => "safe",
                CompactLevel::Balanced => "balanced",
                CompactLevel::Aggressive => "aggressive",
            },
            backend,
        }
    }
}

struct Inner {
    tx: Sender<Request>,
    cancel: Arc<AtomicBool>,
    /// Last search epoch; queued scans for older epochs are abandoned immediately.
    epoch: Arc<std::sync::atomic::AtomicU64>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.tx.send(Request::Shutdown);
        if let Some(handle) = self.join.lock().expect("engine join").take() {
            let _ = handle.join();
        }
    }
}

/// `Send + Sync` facade over one [`Engine`] running on its own thread.
///
/// Every call blocks until the document thread answers, so parsing and rasterization never run
/// on the caller's thread. Cloning shares the same engine and thread.
#[derive(Clone)]
pub struct EngineHandle {
    inner: Arc<Inner>,
}

impl EngineHandle {
    /// Start the document thread.
    pub fn spawn(tile_budget_mb: Option<usize>) -> Self {
        let (tx, rx) = channel::<Request>();
        // Shared with the engine so a scan can be cancelled while the thread is busy in it; a
        // queued request would only be read after the scan finished.
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_thread = Arc::clone(&cancel);
        let epoch = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let epoch_thread = Arc::clone(&epoch);
        let join = std::thread::Builder::new()
            .name("ofdbox-engine".to_owned())
            .spawn(move || {
                // The engine is `!Send`, so it is created on the thread that owns it.
                worker(Engine::new(tile_budget_mb), cancel_thread, epoch_thread, rx);
            })
            .expect("spawn engine thread");
        Self {
            inner: Arc::new(Inner {
                tx,
                join: Mutex::new(Some(join)),
                cancel,
                epoch,
            }),
        }
    }

    /// Ask a running scan to stop at the next page boundary.
    pub fn cancel_search(&self) {
        self.inner.cancel.store(true, Ordering::Relaxed);
    }

    fn call<T>(&self, make: impl FnOnce(Sender<T>) -> Request) -> Option<T> {
        let (tx, rx) = channel();
        self.inner.tx.send(make(tx)).ok()?;
        rx.recv().ok()
    }

    /// Register bundled fonts (see [`Engine::set_fonts`]).
    pub fn set_fonts(&self, fonts: Vec<(String, Vec<u8>)>) {
        let _ = self.inner.tx.send(Request::SetFonts { fonts });
    }

    /// Change the scene compaction preset; returns the new content generation.
    pub fn set_compact_level(&self, level: CompactLevel) -> u64 {
        self.call(|reply| Request::SetCompactLevel { level, reply })
            .unwrap_or(0)
    }

    /// Choose the rasterizer for the next document (`"gpu"` falls back to CPU when unavailable).
    pub fn set_backend(&self, backend: &str) -> Result<String, EngineError> {
        let backend = match backend {
            "gpu" => BackendKind::Wgpu,
            _ => BackendKind::Cpu,
        };
        self.call(|reply| Request::SetBackend { backend, reply })
            .unwrap_or_else(|| Err(EngineError::new("engine", "document thread stopped")))
    }

    /// Current render settings.
    pub fn render_options(&self) -> RenderOptionsInfo {
        self.call(|reply| Request::RenderOptions { reply })
            .unwrap_or_else(|| RenderOptionsInfo::new(CompactLevel::Safe, "cpu"))
    }

    /// Open a document from bytes.
    pub fn open_bytes(
        &self,
        name: &str,
        bytes: Vec<u8>,
        password: Option<String>,
    ) -> Result<DocInfo, EngineError> {
        self.call(|reply| Request::Open {
            name: name.to_owned(),
            bytes,
            password,
            reply,
        })
        .unwrap_or_else(|| Err(EngineError::new("engine", "document thread stopped")))
    }

    /// Open a document from disk.
    pub fn open_path(&self, path: &Path, password: Option<String>) -> Result<DocInfo, EngineError> {
        self.call(|reply| Request::OpenPath {
            path: path.to_path_buf(),
            password,
            reply,
        })
        .unwrap_or_else(|| Err(EngineError::new("engine", "document thread stopped")))
    }

    /// PNG tile bytes.
    pub fn tile_png(
        &self,
        page: u32,
        dpi: u32,
        col: u32,
        row: u32,
        generation: u64,
    ) -> Result<Option<Vec<u8>>, EngineError> {
        self.call(|reply| Request::Tile {
            page,
            dpi,
            col,
            row,
            generation,
            reply,
        })
        .unwrap_or_else(|| Err(EngineError::new("engine", "document thread stopped")))
    }

    /// Raw RGBA tile bytes (see `Engine::tile_rgba`).
    pub fn tile_rgba(
        &self,
        page: u32,
        dpi: u32,
        col: u32,
        row: u32,
        generation: u64,
    ) -> Result<Option<TileImage>, EngineError> {
        self.call(|reply| Request::TileRgba {
            page,
            dpi,
            col,
            row,
            generation,
            reply,
        })
        .unwrap_or_else(|| Err(EngineError::new("engine", "document thread stopped")))
    }

    /// PNG thumbnail bytes.
    pub fn thumbnail_png(&self, page: usize, width: u32) -> Result<Vec<u8>, EngineError> {
        self.call(|reply| Request::Thumbnail { page, width, reply })
            .unwrap_or_else(|| Err(EngineError::new("engine", "document thread stopped")))
    }

    /// Search results grouped per page.
    pub fn search(&self, query: &str) -> Result<Vec<SearchHit>, EngineError> {
        self.call(|reply| Request::Search {
            query: query.to_owned(),
            reply,
        })
        .unwrap_or_else(|| Err(EngineError::new("engine", "document thread stopped")))
    }

    /// Flattened outline.
    pub fn outline(&self) -> Vec<OutlineItem> {
        self.call(|reply| Request::Outline { reply })
            .unwrap_or_default()
    }

    /// Embedded attachments of the open document.
    pub fn attachments(&self) -> Vec<AttachmentInfo> {
        self.call(|reply| Request::Attachments { reply })
            .unwrap_or_default()
    }

    /// Read one attachment's content.
    pub fn attachment_bytes(&self, id: u64) -> Result<Vec<u8>, EngineError> {
        self.call(|reply| Request::AttachmentBytes { id, reply })
            .unwrap_or_else(|| Err(EngineError::new("engine", "document thread stopped")))
    }

    /// Text position at a page point (millimetres).
    pub fn hit_test(&self, page: usize, x: f64, y: f64) -> Result<Option<TextPos>, EngineError> {
        self.call(|reply| Request::HitTest { page, x, y, reply })
            .unwrap_or_else(|| Err(EngineError::new("engine", "document thread stopped")))
    }

    /// Streaming search: `emit` receives one batch per matching page and may stop the scan.
    pub fn search_stream(
        &self,
        query: &str,
        emit: Box<dyn FnMut(SearchBatch) -> bool + Send>,
    ) -> Result<(), EngineError> {
        let epoch = self.inner.epoch.fetch_add(1, Ordering::Relaxed) + 1;
        self.call(|reply| Request::SearchStream {
            query: query.to_owned(),
            epoch,
            emit,
            reply,
        })
        .unwrap_or_else(|| Err(EngineError::new("engine", "document thread stopped")))
    }

    /// Selected text and rectangles between two positions.
    pub fn selection(&self, anchor: TextPos, focus: TextPos) -> Result<SelectionInfo, EngineError> {
        self.call(|reply| Request::Selection {
            anchor,
            focus,
            reply,
        })
        .unwrap_or_else(|| Err(EngineError::new("engine", "document thread stopped")))
    }

    /// Cache counters.
    pub fn stats(&self) -> EngineStats {
        self.call(|reply| Request::Stats { reply })
            .unwrap_or(EngineStats {
                pages: 0,
                tile_count: 0,
                tile_bytes: 0,
                generation: 0,
            })
    }

    /// Current content generation.
    pub fn generation(&self) -> u64 {
        self.call(|reply| Request::Generation { reply })
            .unwrap_or(0)
    }

    /// Names of the fonts that built pages reported as missing.
    pub fn missing_fonts(&self) -> Vec<String> {
        self.call(|reply| Request::MissingFonts { reply })
            .unwrap_or_default()
    }

    /// Release the document.
    pub fn close(&self) {
        let _ = self.inner.tx.send(Request::Close);
    }
}

fn worker(
    engine: Engine,
    cancel: Arc<AtomicBool>,
    epochs: Arc<std::sync::atomic::AtomicU64>,
    rx: Receiver<Request>,
) {
    while let Ok(request) = rx.recv() {
        match request {
            Request::Open {
                name,
                bytes,
                password,
                reply,
            } => {
                let _ = reply.send(engine.open_bytes(&name, bytes, password));
            }
            Request::OpenPath {
                path,
                password,
                reply,
            } => {
                let _ = reply.send(engine.open_path(&path, password));
            }
            Request::Tile {
                page,
                dpi,
                col,
                row,
                generation,
                reply,
            } => {
                let _ = reply.send(engine.tile_png(page, dpi, col, row, generation));
            }
            Request::TileRgba {
                page,
                dpi,
                col,
                row,
                generation,
                reply,
            } => {
                let _ = reply.send(engine.tile_rgba(page, dpi, col, row, generation));
            }
            Request::Thumbnail { page, width, reply } => {
                let _ = reply.send(engine.thumbnail_png(page, width));
            }
            Request::Search { query, reply } => {
                let _ = reply.send(engine.search(&query));
            }
            Request::Outline { reply } => {
                let _ = reply.send(engine.outline());
            }
            Request::Attachments { reply } => {
                let _ = reply.send(engine.attachments());
            }
            Request::AttachmentBytes { id, reply } => {
                let _ = reply.send(engine.attachment_bytes(id));
            }
            Request::Stats { reply } => {
                let _ = reply.send(engine.stats());
            }
            Request::Generation { reply } => {
                let _ = reply.send(engine.generation());
            }
            Request::MissingFonts { reply } => {
                let _ = reply.send(engine.missing_fonts());
            }
            Request::SetFonts { fonts } => engine.set_fonts(fonts),
            Request::SetCompactLevel { level, reply } => {
                let _ = reply.send(engine.set_compact_level(level));
            }
            Request::SetBackend { backend, reply } => {
                engine.set_backend(backend);
                let _ = reply.send(Ok(engine.backend().to_owned()));
            }
            Request::RenderOptions { reply } => {
                let _ = reply.send(RenderOptionsInfo::new(
                    engine.compact_level(),
                    engine.backend(),
                ));
            }
            Request::HitTest { page, x, y, reply } => {
                let _ = reply.send(engine.hit_test(page, x, y));
            }
            Request::Selection {
                anchor,
                focus,
                reply,
            } => {
                let _ = reply.send(engine.selection(anchor, focus));
            }
            Request::SearchStream {
                query,
                epoch,
                emit,
                reply,
            } => {
                let _ = reply.send(engine.search_stream(&query, &cancel, epoch, &epochs, emit));
            }
            Request::Close => engine.close(),
            Request::Shutdown => break,
        }
    }
}

fn doc_info(source: &TileSource, name: &str, page_count: usize) -> DocInfo {
    let sizes = source.core().page_sizes().to_vec();
    let mut outline = Vec::new();
    flatten_outline(source.core().session().outline(), 0, &mut outline);
    DocInfo {
        name: name.to_owned(),
        page_count,
        page_sizes_mm: sizes,
        has_missing_fonts: source.core().session().has_missing_fonts(),
        outline,
    }
}

fn flatten_outline(
    items: &[ofdbox_folio::ir::OutlineItem],
    depth: usize,
    out: &mut Vec<OutlineItem>,
) {
    for item in items {
        out.push(OutlineItem {
            title: item.title.clone(),
            page: item.destination.page,
            depth,
        });
        flatten_outline(&item.children, depth + 1, out);
    }
}

fn is_markdown(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

fn open_error(error: ofdbox_reader_view::TileSourceError) -> EngineError {
    let code = match &error {
        ofdbox_reader_view::TileSourceError::View(view) if view.is_password_required() => {
            "password"
        }
        ofdbox_reader_view::TileSourceError::View(view) if view.is_password_incorrect() => {
            "password-invalid"
        }
        ofdbox_reader_view::TileSourceError::View(_) => "format",
        _ => "engine",
    };
    EngineError::new(code, error.to_string())
}
