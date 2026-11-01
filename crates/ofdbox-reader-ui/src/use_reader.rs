use std::sync::Arc;

use dioxus::prelude::*;
use ofdbox_reader_core::{
    AttachmentId, AttachmentInfo, CompactLevel, FontMatchPolicy, OutlineItem, ReaderSession, Rect,
    SearchHitInfo, TextPosition, ThumbnailOptions,
};

/// Reader state and operation entry points.
#[derive(Clone, Copy, PartialEq)]
pub struct ReaderHandle {
    session: Signal<Option<ReaderSession>>,
    /// PNG data URL of the current page.
    pub page_url: Signal<Option<String>>,
    /// Last error.
    pub error: Signal<Option<String>>,
    /// Whether a render is in progress.
    pub loading: Signal<bool>,
    /// Blocking loading hint (e.g. "loading fonts..."); while `Some`
    /// the page area only shows the hint instead of tiles/thumbnails.
    pub loading_message: Signal<Option<String>>,
    /// Whether the settings dialog is open.
    pub settings_open: Signal<bool>,
    /// Scene compaction level used for rendering.
    pub compact_level: Signal<CompactLevel>,
    /// Page count.
    pub page_count: Signal<usize>,
    /// Current page index, 0-based.
    pub current_page: Signal<usize>,
    /// Current file name.
    pub file_name: Signal<Option<String>>,
    /// Document waiting for a password (name, bytes).
    pub password_pending: Signal<Option<(String, Vec<u8>)>>,
    /// Password error message.
    pub password_error: Signal<Option<String>>,
    /// Thumbnail per page (PNG data URL).
    pub thumbnails: Signal<Vec<Option<String>>>,
    /// Search input.
    pub search_query: Signal<String>,
    /// Cross-page search results.
    pub search_results: Signal<Vec<SearchHitInfo>>,
    /// Search error.
    pub search_error: Signal<Option<String>>,
    /// Selection start page (1-based in the UI).
    pub selection_start_page: Signal<String>,
    /// Selection start character offset.
    pub selection_start_char: Signal<String>,
    /// Selection end page (1-based in the UI).
    pub selection_end_page: Signal<String>,
    /// Selection end character offset.
    pub selection_end_char: Signal<String>,
    /// Cross-page selection result.
    pub selection_result: Signal<Option<String>>,
    /// Selection error.
    pub selection_error: Signal<Option<String>>,
    /// Render diagnostics of the current page (skipped images, degraded masks); the page still shows.
    pub render_diagnostics: Signal<Vec<String>>,
    /// Document outline, filled after opening.
    pub outline: Signal<Vec<OutlineItem>>,
    /// Document attachments, filled after opening.
    pub attachments: Signal<Vec<AttachmentInfo>>,
    /// Current page size in millimeters.
    pub page_size: Signal<(f64, f64)>,
    /// Selection highlight rects of the current page (mm).
    pub selection_rects: Signal<Vec<Rect>>,
    /// Text selected by the last drag.
    pub selected_text: Signal<Option<String>>,
    /// Page zoom on top of the reading-mode base (1.0 = exactly fitted).
    pub zoom: Signal<f64>,
    /// Reading mode (zoom base).
    pub mode: Signal<DisplayMode>,
    /// Available page-area size (CSS px, padding removed).
    pub stage_size: Signal<(f64, f64)>,
    /// Whether continuous scrolling is active.
    pub continuous: Signal<bool>,
    /// Per-page data URLs for continuous mode (cached per page).
    pub page_urls: Signal<Vec<Option<String>>>,
    /// Page sizes (mm) fetched at open time, used to reserve space in continuous mode.
    pub page_sizes: Signal<Vec<(f64, f64)>>,
    /// Tile URL prefix; with `Some` tiles render via the display core, otherwise whole-page data URLs.
    ///
    /// Only the desktop provides the `ofdbox://` protocol; web/mobile keep whole-page rendering.
    pub tile_base: Signal<Option<String>>,
    /// Tile content generation; must match the desktop tile service or requests 404.
    pub tile_generation: Signal<u64>,
    /// Whether web blob-tile rendering is enabled (wasm rasterization + `URL.createObjectURL`).
    pub web_tiles: Signal<bool>,
    /// Blob-tile version, bumped when new images are ready or content is invalidated (triggers repaint).
    pub tile_blob_epoch: Signal<u64>,
    thumbnail_epoch: Signal<u64>,
    /// Pending thumbnail queue (sorted by distance to the visible range, on-screen first).
    thumbnail_queue: Signal<Vec<usize>>,
    /// Center page of the visible thumbnail range, used for priority and eviction.
    thumbnail_anchor: Signal<usize>,
    /// Whether the thumbnail worker is running (only one at a time).
    thumbnail_running: Signal<bool>,
    generate_thumbnails: bool,
    thumbnail_options: ThumbnailOptions,
    font_policy: Signal<FontMatchPolicy>,
}

/// CSS pixels per millimeter at 96 dpi.
pub const PX_PER_MM: f64 = 96.0 / 25.4;

/// Pixel slack reserved by the fit modes.
///
/// Browsers round `scrollHeight` up and `clientHeight` to the nearest integer, so a page
/// that exactly fills the area can produce a stray scrollbar; 2px of slack avoids
/// "fit height with a scrollbar" (visually invisible).
pub const FIT_SLACK: f64 = 2.0;

/// Thumbnails rendered first after opening (centered on the current page; enough for the sidebar).
const THUMBNAIL_INITIAL: usize = 12;
/// Thumbnail cache cap: evict the ones farthest from the visible range.
const THUMBNAIL_CACHE_LIMIT: usize = 60;
/// Extra pages prefetched beyond the visible range.
const THUMBNAIL_MARGIN: usize = 3;
/// Thumbnail queue cap: while dragging fast, keep only the pages nearest the visible range.
const THUMBNAIL_QUEUE_LIMIT: usize = 48;

/// Zoom is clamped to 10%-800%.
pub fn clamp_zoom(zoom: f64) -> f64 {
    if zoom.is_finite() {
        zoom.clamp(0.1, 8.0)
    } else {
        1.0
    }
}

/// Display mode: how the zoom factor is computed (1.0 = actual size).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DisplayMode {
    /// Actual size: 100%, one millimeter at 96 dpi.
    ActualSize,
    /// Fit width: the **widest** page fills the available width.
    FitWidth,
    /// Fit height: the **tallest** page fills the available height.
    FitHeight,
    /// Fit page: the **current page** is fully visible (smaller of width/height).
    FitPage,
    /// Manual zoom (after the user clicks a zoom button, no mode stays selected).
    #[default]
    Custom,
}

impl DisplayMode {
    /// Display name.
    pub fn label(self) -> &'static str {
        match self {
            Self::ActualSize => "实际大小",
            Self::FitWidth => "自适应宽度",
            Self::FitHeight => "自适应高度",
            Self::FitPage => "自适应页面",
            Self::Custom => "自定义",
        }
    }

    /// Whether the mode computes the zoom automatically.
    pub fn is_fit(self) -> bool {
        matches!(self, Self::FitWidth | Self::FitHeight | Self::FitPage)
    }
}

/// CSS pixel size of a page at actual size (100%).
pub fn actual_size(page_mm: (f64, f64)) -> (f64, f64) {
    (
        page_mm.0.max(0.1) * PX_PER_MM,
        page_mm.1.max(0.1) * PX_PER_MM,
    )
}

/// Zoom factor for a display mode; returns `current_zoom` unchanged for `Custom`.
///
/// - fit width/height use the largest page of the **whole document** so no page overflows;
/// - fit page uses the **current page**, fully visible.
pub fn zoom_for_mode(
    mode: DisplayMode,
    stage: (f64, f64),
    pages: &[(f64, f64)],
    current: usize,
    current_zoom: f64,
) -> f64 {
    let (stage_width, stage_height) = (stage.0.max(1.0), stage.1.max(1.0));
    // Fit modes reserve FIT_SLACK to avoid sub-pixel rounding producing a scrollbar.
    let fit_width = (stage_width - FIT_SLACK).max(1.0);
    let fit_height = (stage_height - FIT_SLACK).max(1.0);
    let pages: Vec<(f64, f64)> = pages
        .iter()
        .copied()
        .filter(|(width, height)| *width > 0.0 && *height > 0.0)
        .collect();
    let widest = pages
        .iter()
        .map(|(width, _)| *width)
        .fold(0.0_f64, f64::max);
    let tallest = pages
        .iter()
        .map(|(_, height)| *height)
        .fold(0.0_f64, f64::max);
    let current_page = pages
        .get(current)
        .copied()
        .or_else(|| pages.first().copied())
        .unwrap_or((210.0, 297.0));
    match mode {
        DisplayMode::ActualSize => 1.0,
        DisplayMode::FitWidth if widest > 0.0 => fit_width / (widest * PX_PER_MM),
        DisplayMode::FitHeight if tallest > 0.0 => fit_height / (tallest * PX_PER_MM),
        DisplayMode::FitPage => {
            let (width, height) = actual_size(current_page);
            (fit_width / width).min(fit_height / height)
        }
        _ => current_zoom,
    }
}

/// On-screen page size in CSS px.
///
/// Floored to whole pixels: browsers round sub-pixel sizes up, which can produce a stray
/// scrollbar when the page exactly fits.
pub fn page_display_size(zoom: f64, page_mm: (f64, f64)) -> (f64, f64) {
    let (width, height) = actual_size(page_mm);
    let zoom = clamp_zoom(zoom);
    (
        (width * zoom).floor().max(1.0),
        (height * zoom).floor().max(1.0),
    )
}

/// Create reader state in a component (desktop/web generate thumbnails by default).
pub fn use_reader() -> ReaderHandle {
    use_reader_with_thumbnails(true)
}

/// Create reader state with thumbnail generation disabled (e.g. mobile).
pub fn use_reader_with_thumbnails(generate_thumbnails: bool) -> ReaderHandle {
    ReaderHandle {
        session: use_signal(|| None::<ReaderSession>),
        page_url: use_signal(|| None::<String>),
        error: use_signal(|| None::<String>),
        loading: use_signal(|| false),
        loading_message: use_signal(|| None::<String>),
        settings_open: use_signal(|| false),
        compact_level: use_signal(|| CompactLevel::Safe),
        page_count: use_signal(|| 0usize),
        current_page: use_signal(|| 0usize),
        file_name: use_signal(|| None::<String>),
        password_pending: use_signal(|| None::<(String, Vec<u8>)>),
        password_error: use_signal(|| None::<String>),
        thumbnails: use_signal(Vec::new),
        search_query: use_signal(String::new),
        search_results: use_signal(Vec::new),
        search_error: use_signal(|| None::<String>),
        selection_start_page: use_signal(|| "1".to_owned()),
        selection_start_char: use_signal(|| "0".to_owned()),
        selection_end_page: use_signal(|| "2".to_owned()),
        selection_end_char: use_signal(|| "5".to_owned()),
        selection_result: use_signal(|| None::<String>),
        selection_error: use_signal(|| None::<String>),
        render_diagnostics: use_signal(Vec::new),
        outline: use_signal(Vec::new),
        attachments: use_signal(Vec::new),
        page_size: use_signal(|| (0.0, 0.0)),
        selection_rects: use_signal(Vec::new),
        selected_text: use_signal(|| None::<String>),
        zoom: use_signal(|| 1.0_f64),
        // Default reading mode: actual size (1:1) with continuous scrolling.
        mode: use_signal(|| DisplayMode::ActualSize),
        stage_size: use_signal(|| (0.0_f64, 0.0_f64)),
        continuous: use_signal(|| true),
        page_urls: use_signal(Vec::new),
        page_sizes: use_signal(Vec::new),
        tile_base: use_signal(|| None::<String>),
        tile_generation: use_signal(|| 0u64),
        web_tiles: use_signal(|| false),
        tile_blob_epoch: use_signal(|| 0u64),
        thumbnail_epoch: use_signal(|| 0u64),
        thumbnail_queue: use_signal(Vec::new),
        thumbnail_anchor: use_signal(|| 0usize),
        thumbnail_running: use_signal(|| false),
        generate_thumbnails,
        thumbnail_options: ThumbnailOptions::default(),
        font_policy: use_signal(FontMatchPolicy::default),
    }
}

impl ReaderHandle {
    /// Open an in-memory document.
    pub fn open_bytes(&mut self, name: String, bytes: Vec<u8>) {
        self.open_with_password(name, bytes, None);
    }

    /// Open an in-memory document with a password; keeps the bytes pending on a wrong password.
    pub fn open_with_password(&mut self, name: String, bytes: Vec<u8>, password: Option<String>) {
        self.open_with_password_fonts(name, bytes, password, None);
    }

    /// Open a document, optionally injecting fonts first.
    ///
    /// DOCX lays out at open time, so the web build must load local fonts first.
    pub fn open_with_password_fonts(
        &mut self,
        name: String,
        bytes: Vec<u8>,
        password: Option<String>,
        fonts: Option<(
            Vec<(String, std::sync::Arc<[u8]>)>,
            Option<std::sync::Arc<[u8]>>,
        )>,
    ) {
        self.loading.set(true);
        self.error.set(None);
        self.search_results.set(Vec::new());
        self.search_error.set(None);
        self.selection_result.set(None);
        self.selection_error.set(None);
        self.render_diagnostics.set(Vec::new());
        self.outline.set(Vec::new());
        self.attachments.set(Vec::new());
        self.selection_rects.set(Vec::new());
        self.selected_text.set(None);

        let mut session = ReaderSession::default();
        session.set_thumbnail_options(self.thumbnail_options);
        session.set_font_policy((self.font_policy)());
        session.set_compact_level((self.compact_level)());
        let result = match fonts {
            Some((fonts, fallback)) => {
                session.open_bytes_with_fonts(bytes.clone(), password.as_deref(), fonts, fallback)
            }
            None => session.open_bytes_with_password(bytes.clone(), password.as_deref()),
        };

        match result {
            Ok(count) => {
                self.outline.set(session.outline().to_vec());
                self.attachments.set(session.attachments().to_vec());
                // Fetch all page sizes once for continuous-mode placeholders.
                let sizes: Vec<(f64, f64)> = (0..count)
                    .map(|index| session.page_size(index).unwrap_or((0.0, 0.0)))
                    .collect();
                *self.session.write() = Some(session);
                self.page_count.set(count);
                self.page_sizes.set(sizes);
                self.current_page.set(0);
                self.file_name.set(Some(name));
                self.password_pending.set(None);
                self.password_error.set(None);
                self.page_urls.set(vec![None; count]);
                self.refresh();
                // Fit modes recompute the zoom from the new document page size.
                if (self.mode)().is_fit() {
                    self.set_mode((self.mode)());
                }
                if (self.continuous)() {
                    self.render_pages(0, 1);
                }
                self.scroll_to_top();
                self.restart_thumbnails();
            }
            Err(error) if error.is_password_required() || error.is_password_incorrect() => {
                let message = error
                    .is_password_incorrect()
                    .then(|| "incorrect password, please try again".to_owned());
                self.password_pending.set(Some((name, bytes)));
                self.password_error.set(message);
                self.loading.set(false);
            }
            Err(error) => {
                self.error
                    .set(Some(format!("failed to open document: {error}")));
                self.loading.set(false);
            }
        }
    }

    /// Submit the password and continue opening.
    pub fn submit_password(&mut self, password: String) {
        if let Some((name, bytes)) = (self.password_pending)().clone() {
            self.open_with_password(name, bytes, Some(password));
        }
    }

    /// Cancel password entry.
    pub fn cancel_password(&mut self) {
        self.password_pending.set(None);
        self.password_error.set(None);
    }

    /// Reopen the document after late fonts arrive (DOCX must re-layout), keeping the position.
    pub fn reopen_with_fonts(
        &mut self,
        name: String,
        bytes: Vec<u8>,
        fonts: Vec<(String, std::sync::Arc<[u8]>)>,
        fallback: Option<std::sync::Arc<[u8]>>,
    ) {
        let page = (self.current_page)();
        let zoom = (self.zoom)();
        let mode = (self.mode)();
        let continuous = (self.continuous)();
        self.open_with_password_fonts(name, bytes, None, Some((fonts, fallback)));
        let count = (self.page_count)();
        if count == 0 {
            return;
        }
        self.current_page.set(page.min(count - 1));
        self.zoom.set(zoom);
        self.mode.set(mode);
        self.continuous.set(continuous);
        self.refresh();
        self.restart_thumbnails();
    }

    /// Enable/disable tile rendering. `base` is the tile URL prefix (platform specific).
    pub fn set_tile_base(&mut self, base: Option<String>) {
        self.tile_base.set(base);
    }

    /// Sync the tile content generation (called by the desktop after open/font injection).
    pub fn set_tile_generation(&mut self, generation: u64) {
        self.tile_generation.set(generation);
    }

    /// Whether tiles render via the display core (desktop protocol or web blob tiles).
    pub fn tiles_enabled(&self) -> bool {
        (self.tile_base)().is_some() || (self.web_tiles)()
    }

    /// Enable/disable web blob-tile rendering.
    pub fn set_web_tiles(&mut self, enabled: bool) {
        self.web_tiles.set(enabled);
    }

    /// Whether web blob tiles are enabled.
    pub fn web_tiles_enabled(&self) -> bool {
        (self.web_tiles)()
    }

    /// Notify that new blob tiles are ready (or content is invalidated) to trigger a repaint.
    pub fn bump_tile_blobs(&mut self) {
        let epoch = (self.tile_blob_epoch)().wrapping_add(1);
        self.tile_blob_epoch.set(epoch);
    }

    /// Set the blocking loading hint; while `Some`, only the hint is shown.
    pub fn set_loading_message(&mut self, message: Option<String>) {
        self.loading_message.set(message);
    }

    /// Finish blocking load: clear the hint and start rendering pages/thumbnails.
    pub fn finish_loading(&mut self) {
        self.set_loading_message(None);
        self.refresh();
        self.restart_thumbnails();
    }

    /// Open the settings dialog.
    pub fn open_settings(&mut self) {
        self.settings_open.set(true);
    }

    /// Close the settings dialog.
    pub fn close_settings(&mut self) {
        self.settings_open.set(false);
    }

    /// Set the scene compaction level used for rendering.
    ///
    /// Compaction only affects render copies; text selection, search and export
    /// keep using the original scene.
    pub fn set_compact_level(&mut self, level: CompactLevel) {
        if (self.compact_level)() == level {
            return;
        }
        self.compact_level.set(level);
        let applied = {
            let mut session = self.session.write();
            session.as_mut().is_some_and(|session| {
                session.set_compact_level(level);
                true
            })
        };
        if applied {
            self.refresh();
            self.restart_thumbnails();
        }
    }

    /// Re-render the current page.
    pub fn refresh(&mut self) {
        self.loading.set(true);
        // Selection state becomes invalid after a page or document change.
        self.selection_rects.set(Vec::new());
        self.selected_text.set(None);

        // Tile mode: the display core rasterizes visible tiles, so skip whole-page rendering
        // (otherwise every page turn renders an unused full-page image).
        if self.tiles_enabled() {
            self.page_url.set(None);
            self.render_diagnostics.set(Vec::new());
            self.error.set(None);
            let size = self.current_page_size();
            self.page_size.set(size);
            self.loading.set(false);
            return;
        }

        let result = {
            let mut session = self.session.write();
            session.as_mut().map(ReaderSession::render_current)
        };

        match result {
            Some(Ok(page)) => {
                self.render_diagnostics.set(
                    page.diagnostics
                        .iter()
                        .map(|diagnostic| diagnostic.message.clone())
                        .collect(),
                );
                self.page_url.set(Some(page.data_url()));
                self.error.set(None);
            }
            Some(Err(error)) => {
                self.render_diagnostics.set(Vec::new());
                self.page_url.set(None);
                self.error
                    .set(Some(format!("failed to render this page: {error}")));
            }
            None => {
                self.render_diagnostics.set(Vec::new());
                self.page_url.set(None);
                self.error.set(Some("no document is open".to_owned()));
            }
        }

        // In continuous mode the cache must be rebuilt after a page or document change.
        if (self.continuous)() {
            self.render_pages(
                (self.current_page)().saturating_sub(1),
                (self.current_page)() + 1,
            );
        }
        let size = self.current_page_size();
        self.page_size.set(size);
        self.loading.set(false);
    }

    /// Current page size in millimeters; (0, 0) when unavailable.
    fn current_page_size(&mut self) -> (f64, f64) {
        let index = (self.current_page)();
        let mut session = self.session.write();
        session
            .as_mut()
            .and_then(|session| session.page_size(index).ok())
            .unwrap_or((0.0, 0.0))
    }

    /// Hit test on the current page; millimeters, top-left origin.
    pub fn hit_test(
        &mut self,
        page: usize,
        x: f64,
        y: f64,
    ) -> Result<Option<TextPosition>, String> {
        let mut session = self.session.write();
        session
            .as_mut()
            .ok_or_else(|| "no document is open".to_owned())?
            .hit_test(page, x, y)
            .map_err(|error| error.to_string())
    }

    /// Selection text between anchor and focus.
    pub fn selection_text_between(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<String, String> {
        let mut session = self.session.write();
        session
            .as_mut()
            .ok_or_else(|| "no document is open".to_owned())?
            .selection_text_between(anchor, focus)
            .map_err(|error| error.to_string())
    }

    /// Page rects between anchor and focus.
    pub fn selection_rects_between(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<Vec<(usize, Vec<Rect>)>, String> {
        let mut session = self.session.write();
        session
            .as_mut()
            .ok_or_else(|| "no document is open".to_owned())?
            .selection_rects_between(anchor, focus)
            .map_err(|error| error.to_string())
    }

    /// Go to the given page.
    pub fn go_to(&mut self, index: usize) {
        let changed = {
            let mut session = self.session.write();
            session
                .as_mut()
                .is_some_and(|session| session.set_page(index).is_ok())
        };

        if changed {
            self.current_page.set(index);
            self.refresh();
            // Generate the thumbnail on demand so the sidebar does not stay on a placeholder.
            self.ensure_thumbnail(index);
        }
    }

    /// Set the zoom manually (clears the current display mode).
    pub fn set_zoom(&mut self, zoom: f64) {
        self.zoom.set(clamp_zoom(zoom));
        self.mode.set(DisplayMode::Custom);
        self.center_horizontally();
    }

    /// Center the page horizontally after zooming (wider pages start centered).
    pub fn center_horizontally(&self) {
        spawn(async move {
            let _ = document::eval(
                "const center = () => {\n\
                   const stage = document.querySelector('.stage');\n\
                   if (!stage) return;\n\
                   const overflow = stage.scrollWidth - stage.clientWidth;\n\
                   stage.scrollLeft = overflow > 0 ? overflow / 2 : 0;\n\
                 };\n\
                 requestAnimationFrame(() => requestAnimationFrame(center));",
            )
            .await;
        });
    }

    /// Zoom in one step (10%, aligned to multiples of 10%).
    pub fn zoom_in(&mut self) {
        let current = (self.zoom)();
        self.set_zoom(((current + 0.1) * 10.0).round() / 10.0);
    }

    /// Zoom out one step (10%, aligned to multiples of 10%).
    pub fn zoom_out(&mut self) {
        let current = (self.zoom)();
        self.set_zoom(((current - 0.1) * 10.0).round() / 10.0);
    }

    /// Switch the display mode and recompute the zoom from the available area.
    pub fn set_mode(&mut self, mode: DisplayMode) {
        let zoom = zoom_for_mode(
            mode,
            (self.stage_size)(),
            &(self.page_sizes)(),
            (self.current_page)(),
            (self.zoom)(),
        );
        self.mode.set(mode);
        self.zoom.set(clamp_zoom(zoom));
        self.center_horizontally();
    }

    /// Display size of the current page (CSS px).
    pub fn current_display_size(&self) -> (f64, f64) {
        let page = (self.page_sizes)()
            .get((self.current_page)())
            .copied()
            .unwrap_or((210.0, 297.0));
        page_display_size((self.zoom)(), page)
    }

    /// Record the available page-area size (written by PageStage after measuring).
    pub fn set_stage_size(&mut self, size: (f64, f64)) {
        let changed = (size.0 - (self.stage_size)().0).abs() > 0.5
            || (size.1 - (self.stage_size)().1).abs() > 0.5;
        if !changed {
            return;
        }
        self.stage_size.set(size);
        // Fit modes follow the available area (refit after window resize or sidebar collapse).
        let mode = (self.mode)();
        if mode.is_fit() {
            let zoom = zoom_for_mode(
                mode,
                size,
                &(self.page_sizes)(),
                (self.current_page)(),
                (self.zoom)(),
            );
            self.zoom.set(clamp_zoom(zoom));
        }
    }

    /// Toggle continuous scrolling; only the target page renders at first, others lazily.
    pub fn toggle_continuous(&mut self) {
        let next = !(self.continuous)();
        self.continuous.set(next);
        if next {
            // "Current page" is meaningless in continuous mode; fit page becomes fit width.
            if (self.mode)() == DisplayMode::FitPage {
                self.set_mode(DisplayMode::FitWidth);
            }
            let current = (self.current_page)();
            self.page_urls.set(vec![None; (self.page_count)()]);
            self.render_pages(current, current);
            // Keep the reading position when switching to continuous mode instead of jumping to page 1.
            self.scroll_to_page(current);
        } else {
            self.page_urls.set(Vec::new());
            self.scroll_to_top();
        }
    }

    /// Render uncached pages in `[first, last]` (continuous-mode lazy loading).
    pub fn render_pages(&mut self, first: usize, last: usize) {
        // In tile mode the display core rasterizes visible parts on demand; no whole-page cache.
        if self.tiles_enabled() {
            return;
        }
        let count = (self.page_count)();
        if count == 0 {
            return;
        }
        let last = last.min(count - 1);
        let mut urls = (self.page_urls)();
        if urls.len() != count {
            urls = vec![None; count];
        }
        let mut changed = false;
        {
            let mut session = self.session.write();
            let Some(session) = session.as_mut() else {
                return;
            };
            for (index, slot) in urls.iter_mut().enumerate().take(last + 1).skip(first) {
                if slot.is_none()
                    && let Ok(page) = session.render_page(index)
                {
                    *slot = Some(page.data_url());
                    changed = true;
                }
            }
        }
        if changed {
            self.page_urls.set(urls);
        }
    }

    /// Reset the scroll position of the page area and thumbnail list (new document/view switch).
    pub fn scroll_to_top(&self) {
        spawn(async move {
            let _ = document::eval(
                "const stage = document.querySelector('.stage');\n\
                 if (stage) { stage.scrollTop = 0; stage.scrollLeft = 0; }\n\
                 const list = document.querySelector('.page-list');\n\
                 if (list) list.scrollTop = 0;",
            )
            .await;
        });
    }

    /// Scroll the given page to the top of the viewport in continuous mode.
    ///
    /// Wait two frames before measuring: one for Dioxus to update `page_urls`, one for layout;
    /// measure with `getBoundingClientRect` relative to the scroller to avoid offsetParent issues.
    pub fn scroll_to_page(&self, index: usize) {
        spawn(async move {
            let _ = document::eval(&format!(
                "requestAnimationFrame(() => requestAnimationFrame(() => {{\n\
                   const stage = document.querySelector('.stage');\n\
                   const el = document.getElementById('ofd-page-{index}');\n\
                   if (!stage || !el) return;\n\
                   const style = getComputedStyle(stage);\n\
                   const padTop = parseFloat(style.paddingTop) || 0;\n\
                   const offset = el.getBoundingClientRect().top\n\
                                - stage.getBoundingClientRect().top\n\
                                + stage.scrollTop - padTop;\n\
                   stage.scrollTop = Math.max(0, offset);\n\
                 }}));"
            ))
            .await;
        });
    }

    /// Restore fit width.
    pub fn reset_zoom(&mut self) {
        self.set_zoom(1.0);
    }

    /// Turn pages relatively.
    pub fn step(&mut self, delta: isize) {
        let target = {
            let session = self.session.read();
            session.as_ref().map(|session| {
                let count = session.page_count();
                if count == 0 {
                    return 0;
                }
                let current = session.current_page() as isize;
                (current + delta).clamp(0, count as isize - 1) as usize
            })
        };

        if let Some(index) = target {
            // In continuous mode, scroll the target page to the top; single-page mode does not need it.
            if (self.continuous)() {
                self.jump_to_page(index);
            } else {
                self.go_to(index);
            }
        }
    }

    /// Run a cross-page search.
    pub fn run_search(&mut self) {
        let query = (self.search_query)().trim().to_owned();
        self.search_error.set(None);
        if query.is_empty() {
            self.search_results.set(Vec::new());
            return;
        }
        let result = {
            let mut session = self.session.write();
            session.as_mut().map(|session| session.search(&query))
        };
        match result {
            Some(Ok(hits)) => self.search_results.set(hits),
            Some(Err(error)) => {
                self.search_results.set(Vec::new());
                self.search_error.set(Some(error.to_string()));
            }
            None => self
                .search_error
                .set(Some("no document is open".to_owned())),
        }
    }

    /// Jump to the page of a search hit or outline entry; in continuous mode scroll it to the top.
    pub fn jump_to_page(&mut self, page: usize) {
        self.go_to(page);
        if (self.continuous)() {
            self.scroll_to_page(page);
        }
    }

    /// Run a cross-page selection.
    pub fn run_selection(&mut self) {
        self.selection_error.set(None);
        self.selection_result.set(None);

        let start_page = parse_page(&(self.selection_start_page)());
        let start_char = parse_char(&(self.selection_start_char)());
        let end_page = parse_page(&(self.selection_end_page)());
        let end_char = parse_char(&(self.selection_end_char)());
        let (Some(start_page), Some(start_char), Some(end_page), Some(end_char)) =
            (start_page, start_char, end_page, end_char)
        else {
            self.selection_error
                .set(Some("invalid page or character offset".to_owned()));
            return;
        };

        let result = {
            let mut session = self.session.write();
            session
                .as_mut()
                .map(|session| session.selection_text(start_page, start_char, end_page, end_char))
        };
        match result {
            Some(Ok(text)) => self.selection_result.set(Some(text)),
            Some(Err(error)) => self.selection_error.set(Some(error.to_string())),
            None => self
                .selection_error
                .set(Some("no document is open".to_owned())),
        }
    }

    /// Set thumbnail options; regenerate immediately when a document is open.
    pub fn set_thumbnail_options(&mut self, options: ThumbnailOptions) {
        self.thumbnail_options = options;

        if let Some(session) = self.session.write().as_mut() {
            session.set_thumbnail_options(options);
        }

        self.restart_thumbnails();
    }

    /// Current thumbnail options.
    pub fn thumbnail_options(&self) -> ThumbnailOptions {
        self.thumbnail_options
    }

    /// Whether the current document/page is missing fonts.
    pub fn has_missing_fonts(&self) -> bool {
        let session = self.session.read();
        session
            .as_ref()
            .is_some_and(|session| session.has_missing_fonts())
    }

    /// Font names declared by the current document.
    pub fn font_names(&mut self) -> Vec<String> {
        let mut session = self.session.write();
        session
            .as_mut()
            .and_then(|session| session.font_names().ok())
            .unwrap_or_default()
    }

    /// Inject local fonts and re-render the current page.
    pub fn load_local_fonts(&mut self, fonts: Vec<(String, Vec<u8>)>) {
        self.load_local_fonts_with_fallback(fonts, None);
    }

    pub fn load_local_fonts_with_fallback(
        &mut self,
        fonts: Vec<(String, Vec<u8>)>,
        fallback: Option<Vec<u8>>,
    ) {
        self.load_local_fonts_with_fallback_shared(
            fonts
                .into_iter()
                .map(|(names, bytes)| (names, Arc::from(bytes)))
                .collect(),
            fallback.map(Arc::from),
        );
    }

    /// Inject local fonts (shared bytes).
    ///
    /// The desktop keeps both a text session and a tile display core, so font bytes are
    /// shared through [`Arc`] instead of copying a full CJK font twice.
    pub fn load_local_fonts_with_fallback_shared(
        &mut self,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) {
        let applied = {
            let mut session = self.session.write();
            session.as_mut().is_some_and(|session| {
                if let Some(fallback) = fallback {
                    let _ = session.set_fallback_font_shared(fallback);
                }
                session.set_local_fonts_shared(fonts).is_ok()
            })
        };

        if applied {
            self.refresh();
            self.restart_thumbnails();
        } else {
            self.error
                .set(Some("open an OFD, PDF or DOCX document first".to_owned()));
        }
    }

    pub fn set_font_policy(&mut self, policy: FontMatchPolicy) {
        self.font_policy.set(policy.clone());

        let applied = {
            let mut session = self.session.write();
            session.as_mut().is_some_and(|session| {
                session.set_font_policy(policy);
                true
            })
        };

        if applied {
            self.refresh();
            self.restart_thumbnails();
        }
    }

    pub fn font_policy(&self) -> FontMatchPolicy {
        (self.font_policy)()
    }

    /// Current error text.
    pub fn error_text(&self) -> Option<String> {
        (self.error)()
    }

    /// Read attachment content; returns a displayable error message on failure.
    pub fn attachment_bytes(&mut self, id: AttachmentId) -> Result<Vec<u8>, String> {
        let mut session = self.session.write();
        match session.as_mut() {
            Some(session) => session
                .attachment_bytes(id)
                .map_err(|error| error.to_string()),
            None => Err("no document is open".to_owned()),
        }
    }

    /// Whether a document is open.
    pub fn has_document(&self) -> bool {
        (self.page_count)() > 0
    }

    fn restart_thumbnails(&mut self) {
        // Do not generate thumbnails before fonts/document are ready (avoids missing-glyph previews).
        if (self.loading_message)().is_some() {
            return;
        }
        let count = (self.page_count)();
        let epoch = (self.thumbnail_epoch)() + 1;
        self.thumbnail_epoch.set(epoch);
        self.thumbnail_queue.set(Vec::new());
        self.thumbnail_running.set(false);

        if !self.generate_thumbnails {
            self.thumbnails.set(Vec::new());
            return;
        }

        // Start with the current page, then generate others as the sidebar scrolls.
        let current = (self.current_page)();
        self.thumbnails.set(vec![None; count]);
        self.thumbnail_anchor.set(current);
        let half = THUMBNAIL_INITIAL / 2;
        let start = current.saturating_sub(half);
        let end = (start + THUMBNAIL_INITIAL).min(count);
        for page in start..end {
            self.enqueue_thumbnail(page);
        }
        self.pump_thumbnails();
    }

    /// The sidebar reports the visible thumbnail range (inclusive); generate and reprioritize.
    ///
    /// Only the visible range (plus a small prefetch) enters the queue; no sequential backfill.
    pub fn request_thumbnails(&mut self, first: usize, last: usize) {
        let count = (self.page_count)();
        if count == 0 || !self.generate_thumbnails || last < first {
            return;
        }
        let first = first.min(count - 1);
        let last = last.min(count - 1);
        self.thumbnail_anchor.set((first + last) / 2);
        let start = first.saturating_sub(THUMBNAIL_MARGIN);
        let end = (last + THUMBNAIL_MARGIN).min(count - 1);
        for page in start..=end {
            self.enqueue_thumbnail(page);
        }
        // While dragging fast the anchor keeps changing; re-sort by the new anchor and drop
        // distant pages, otherwise visible pages sit at the tail and look "stuck".
        self.reprioritize_thumbnails();
        self.pump_thumbnails();
    }

    /// Reprioritize the queue by the current anchor and drop distant pages.
    fn reprioritize_thumbnails(&mut self) {
        let anchor = (self.thumbnail_anchor)();
        let mut queue = self.thumbnail_queue.write();
        queue.sort_by_key(|page| page.abs_diff(anchor));
        queue.truncate(THUMBNAIL_QUEUE_LIMIT);
    }

    /// Insert a page into the thumbnail queue (ordered by distance to the visible center).
    fn enqueue_thumbnail(&mut self, page: usize) {
        let count = (self.page_count)();
        if page >= count {
            return;
        }
        let cached = {
            let slots = self.thumbnails.read();
            slots.get(page).is_some_and(|slot| slot.is_some())
        };
        if cached {
            return;
        }
        let anchor = (self.thumbnail_anchor)();
        let mut queue = self.thumbnail_queue.write();
        if queue.contains(&page) {
            return;
        }
        let position = queue
            .iter()
            .position(|queued| queued.abs_diff(anchor) > page.abs_diff(anchor))
            .unwrap_or(queue.len());
        queue.insert(position, page);
    }

    /// Thumbnail worker: generate one at a time and yield a frame in between.
    fn pump_thumbnails(&mut self) {
        if (self.thumbnail_running)() {
            return;
        }
        self.thumbnail_running.set(true);
        let mut handle = *self;
        // Use a root-scope task: panel switches destroy component scopes and cancel the task,
        // leaving `thumbnail_running` stuck at true and no thumbnails generated afterwards.
        spawn(async move {
            // Wait one frame so page/current-page tiles render first.
            let _ = document::eval(
                "await new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve, 0)));",
            )
            .await;

            loop {
                let next = {
                    let mut queue = handle.thumbnail_queue.write();
                    if queue.is_empty() {
                        None
                    } else {
                        Some(queue.remove(0))
                    }
                };
                let Some(page) = next else {
                    break;
                };

                let epoch = (handle.thumbnail_epoch)();
                let thumbnail = {
                    let mut session = handle.session.write();
                    session.as_mut().and_then(|session| {
                        let thumbnail = session.render_thumbnail(page).ok();
                        // Thumbnails pull whole page content into the cache; a tiny thumbnail
                        // is not worth keeping a page resident, so release it after rendering.
                        session.clear_page_cache();
                        thumbnail
                    })
                };
                if (handle.thumbnail_epoch)() != epoch {
                    break;
                }

                if let Some(thumbnail) = thumbnail {
                    {
                        let mut slots = handle.thumbnails.write();
                        if let Some(slot) = slots.get_mut(page) {
                            *slot = Some(thumbnail.data_url());
                        }
                    }
                    let mut handle = handle;
                    handle.evict_thumbnails();
                }

                // Yield a frame per thumbnail: tile rendering and input take priority.
                let _ = document::eval(
                    "await new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve, 0)));",
                )
                .await;
            }

            handle.thumbnail_running.set(false);
            // New requests may have arrived during this round; keep going.
            if !(handle.thumbnail_queue)().is_empty() {
                let mut handle = handle;
                handle.pump_thumbnails();
            } else if let Some(session) = handle.session.write().as_mut() {
                // Drop image/font caches built for thumbnails; they are rebuilt on demand.
                session.clear_render_caches();
            }
        });
    }

    /// Evict the thumbnails farthest from the visible center when over the cache cap.
    fn evict_thumbnails(&mut self) {
        let anchor = (self.thumbnail_anchor)();
        let mut slots = self.thumbnails.write();
        let mut cached: Vec<usize> = slots
            .iter()
            .enumerate()
            .filter_map(|(page, slot)| slot.as_ref().map(|_| page))
            .collect();
        if cached.len() <= THUMBNAIL_CACHE_LIMIT {
            return;
        }
        // Evict farthest first; visible-range thumbnails are never evicted.
        cached.sort_by_key(|page| std::cmp::Reverse(page.abs_diff(anchor)));
        let excess = cached.len() - THUMBNAIL_CACHE_LIMIT;
        for page in cached.into_iter().take(excess) {
            if let Some(slot) = slots.get_mut(page) {
                *slot = None;
            }
        }
    }

    /// Ensure a page thumbnail exists (used when jumping to a far page).
    fn ensure_thumbnail(&mut self, index: usize) {
        if !self.generate_thumbnails {
            return;
        }
        // Treat the target page as the new anchor: old "nearby" entries are meaningless.
        self.thumbnail_anchor.set(index);
        self.enqueue_thumbnail(index);
        self.reprioritize_thumbnails();
        self.pump_thumbnails();
    }

    /// Reset the worker flag when the sidebar panel remounts.
    ///
    /// The task lives in a component scope: closing the panel cancels it, possibly leaving the flag true;
    /// resetting lets the next visible-range request start a worker again.
    pub fn reset_thumbnail_worker(&mut self) {
        self.thumbnail_running.set(false);
    }
}

fn parse_page(value: &str) -> Option<usize> {
    value
        .trim()
        .parse::<usize>()
        .ok()
        .and_then(|value| value.checked_sub(1))
}

fn parse_char(value: &str) -> Option<u32> {
    value.trim().parse::<u32>().ok()
}

#[cfg(test)]
mod tests {
    use super::{
        DisplayMode, FIT_SLACK, PX_PER_MM, actual_size, clamp_zoom, page_display_size,
        zoom_for_mode,
    };

    fn a4() -> (f64, f64) {
        (210.0, 297.0)
    }

    #[test]
    fn actual_size_uses_96_dpi() {
        let size = page_display_size(1.0, a4());
        // Display size is floored to whole pixels; allow 1px of error.
        assert!((size.0 - 210.0 * PX_PER_MM).abs() <= 1.0, "width: {size:?}");
        assert!(
            (size.1 - 297.0 * PX_PER_MM).abs() <= 1.0,
            "height: {size:?}"
        );
        let raw = actual_size(a4());
        assert!(
            (raw.0 - 793.7).abs() < 1.0,
            "A4 width is about 794px: {raw:?}"
        );
    }

    #[test]
    fn fit_width_uses_the_widest_page() {
        // The second page is 420mm wide: filling 800px makes the first page use only 400px.
        let pages = [(210.0, 297.0), (420.0, 297.0)];
        let zoom = zoom_for_mode(DisplayMode::FitWidth, (800.0, 600.0), &pages, 0, 1.0);
        let first = page_display_size(zoom, pages[0]);
        let second = page_display_size(zoom, pages[1]);
        // FIT_SLACK makes it 798 instead of 800; flooring keeps it within the available width.
        assert!(
            second.0 <= 800.0,
            "must not exceed the available width: {second:?}"
        );
        assert!(
            (second.0 - (800.0 - FIT_SLACK)).abs() <= 1.0,
            "the widest page should fill the width: {second:?}"
        );
        assert!(
            (first.0 - second.0 / 2.0).abs() <= 1.0,
            "the narrow page uses the same zoom: {first:?}"
        );
    }

    #[test]
    fn fit_height_uses_the_tallest_page() {
        let pages = [(210.0, 297.0), (210.0, 594.0)];
        let zoom = zoom_for_mode(DisplayMode::FitHeight, (800.0, 600.0), &pages, 0, 1.0);
        let second = page_display_size(zoom, pages[1]);
        assert!(
            second.1 <= 600.0,
            "must not exceed the available height: {second:?}"
        );
        assert!(
            (second.1 - (600.0 - FIT_SLACK)).abs() <= 1.0,
            "the tallest page should fill the height: {second:?}"
        );
    }

    #[test]
    fn fit_page_uses_the_current_page() {
        let pages = [(210.0, 297.0), (210.0, 594.0)];
        let first = zoom_for_mode(DisplayMode::FitPage, (800.0, 600.0), &pages, 0, 1.0);
        let second = zoom_for_mode(DisplayMode::FitPage, (800.0, 600.0), &pages, 1, 1.0);
        assert!(
            first > second,
            "a taller page gets a smaller fit-page zoom: {first} vs {second}"
        );
        // First page: fully inside the viewport with one edge flush.
        let size = page_display_size(first, pages[0]);
        assert!(
            size.0 <= 800.0 && size.1 <= 600.0,
            "the whole page should be inside the viewport: {size:?}"
        );
        assert!(
            (size.1 - (600.0 - FIT_SLACK)).abs() <= 1.0,
            "height flush: {size:?}"
        );
    }

    #[test]
    fn actual_size_mode_ignores_the_viewport() {
        let zoom = zoom_for_mode(DisplayMode::ActualSize, (400.0, 300.0), &[a4()], 0, 3.0);
        assert!((zoom - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn manual_zoom_is_clamped() {
        assert_eq!(clamp_zoom(1.0), 1.0);
        assert_eq!(clamp_zoom(0.01), 0.1);
        assert_eq!(clamp_zoom(9.0), 8.0);
        assert_eq!(clamp_zoom(f64::NAN), 1.0);
    }
}
