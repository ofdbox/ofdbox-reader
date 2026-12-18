//! Display core: document session plus display state, and the frame planning between them.
//!
//! It depends on no UI framework, touches no JS/DOM and owns no canvas. The display half
//! ([`DisplayState`]) is plain `Send` data that a UI thread can own, while the document half
//! ([`ReaderSession`]) stays on whatever thread parses documents; [`ViewCore`] is the convenience
//! wrapper that keeps both in one object for hosts that run them on the same thread.
//!
//! Typical usage:
//! ```ignore
//! let mut core = ViewCore::new();
//! core.open_bytes(bytes)?;
//! core.set_viewport((1280.0, 800.0), 2.0);
//! core.set_mode(DisplayMode::FitWidth);
//! let plan = core.plan();          // tile list + dirty rects + overlays
//! // rasterize plan.tiles one by one, then hand them to the presenter
//! ```

use std::collections::HashMap;
use std::sync::Arc;

use ofdbox_folio::ir::{CompactLevel, CompactOptions, DiagnosticCode, Page, Scene, TextPosition};
use ofdbox_folio::render::RenderPlan;
use ofdbox_reader_core::{OpenHints, ReaderError, ReaderSession, SearchHitInfo};

use crate::display::{DisplayState, ViewParams};
use crate::frame::{FramePlan, OverlayKind, PageOverlay};
use crate::geometry::DisplayMode;
use crate::layout::DocumentLayout;
use crate::raster::TileView;
use crate::tiles::TileKey;

/// Maximum number of compacted page scenes kept per view.
const COMPACT_CACHE_PAGES: usize = 1;

/// Display core error.
#[derive(Debug, thiserror::Error)]
pub enum ViewError {
    /// Document-layer error.
    #[error(transparent)]
    Reader(#[from] ReaderError),
}

impl ViewError {
    /// Whether opening failed because the document needs a password.
    pub fn is_password_required(&self) -> bool {
        match self {
            Self::Reader(error) => error.is_password_required(),
        }
    }

    /// Whether the supplied password was incorrect.
    pub fn is_password_incorrect(&self) -> bool {
        match self {
            Self::Reader(error) => error.is_password_incorrect(),
        }
    }
}

/// Display core: document session + display state.
pub struct ViewCore {
    session: ReaderSession,
    display: DisplayState,
    compact_level: CompactLevel,
    compacted: HashMap<u32, Arc<Scene>>,
    plans: HashMap<u32, Arc<RenderPlan>>,
    missing_fonts: Vec<String>,
}

impl Default for ViewCore {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewCore {
    /// Create an empty display core.
    pub fn new() -> Self {
        Self {
            session: ReaderSession::default(),
            display: DisplayState::new(),
            compact_level: CompactLevel::Safe,
            compacted: HashMap::new(),
            plans: HashMap::new(),
            missing_fonts: Vec::new(),
        }
    }

    /// Open a document and return the page count.
    pub fn open_bytes(&mut self, bytes: Vec<u8>) -> Result<usize, ViewError> {
        let count = self.session.open_bytes(bytes)?;
        self.finish_open(count)
    }

    /// Open an encrypted document with a password and return the page count.
    pub fn open_bytes_with_password(
        &mut self,
        bytes: Vec<u8>,
        password: Option<&str>,
    ) -> Result<usize, ViewError> {
        let count = self.session.open_bytes_with_password(bytes, password)?;
        self.finish_open(count)
    }

    /// Open a document with format hints and return the page count.
    pub fn open_bytes_with_hints(
        &mut self,
        bytes: Vec<u8>,
        password: Option<&str>,
        hints: OpenHints,
    ) -> Result<usize, ViewError> {
        let count = self.session.open_bytes_with_hints(bytes, password, hints)?;
        self.finish_open(count)
    }

    /// Open a document with format hints and explicit decoded-resource budgets.
    pub fn open_bytes_with_hints_and_cache(
        &mut self,
        bytes: Vec<u8>,
        password: Option<&str>,
        hints: OpenHints,
        cache: ofdbox_reader_core::ReaderCacheOptions,
    ) -> Result<usize, ViewError> {
        let count = self
            .session
            .open_bytes_with_hints_and_cache(bytes, password, hints, cache)?;
        self.finish_open(count)
    }

    /// Open a local document without loading it into a byte buffer first.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_path_with_hints_and_cache(
        &mut self,
        path: impl AsRef<std::path::Path>,
        password: Option<&str>,
        hints: OpenHints,
        cache: ofdbox_reader_core::ReaderCacheOptions,
    ) -> Result<usize, ViewError> {
        let count = self
            .session
            .open_path_with_hints_and_cache(path, password, hints, cache)?;
        self.finish_open(count)
    }

    /// Open a document with fonts already injected (DOCX/PPTX layout needs them up front).
    pub fn open_bytes_with_fonts(
        &mut self,
        bytes: Vec<u8>,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) -> Result<usize, ViewError> {
        let count = self
            .session
            .open_bytes_with_fonts(bytes, None, fonts, fallback)?;
        self.finish_open(count)
    }

    /// Open a document with explicit format hints and injected fonts.
    ///
    /// Hosts without a filesystem (the wasm port) cannot infer Markdown from content, so the
    /// format travels with the bytes; DOCX/PPTX/Markdown layout still needs the local faces.
    pub fn open_bytes_with_hints_and_fonts(
        &mut self,
        bytes: Vec<u8>,
        password: Option<&str>,
        hints: OpenHints,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) -> Result<usize, ViewError> {
        let count = self
            .session
            .open_bytes_with_hints_and_fonts(bytes, password, hints, fonts, fallback)?;
        self.finish_open(count)
    }

    fn finish_open(&mut self, count: usize) -> Result<usize, ViewError> {
        // These caches are keyed by page index, so a new document must not inherit them:
        // it would render the previous document's pages.
        self.compacted.clear();
        self.plans.clear();
        self.missing_fonts.clear();
        self.session.set_compact_level(self.compact_level);
        let page_sizes = self.session.page_sizes()?;
        self.display.reset_for_document(page_sizes);
        Ok(count)
    }

    /// Read-only session (outline, attachments, text for the UI).
    pub fn session(&self) -> &ReaderSession {
        &self.session
    }

    /// Mutable session (font injection, search, selection for the UI).
    pub fn session_mut(&mut self) -> &mut ReaderSession {
        &mut self.session
    }

    /// Diagnostic cache counters for memory investigations.
    pub fn debug_cache_counts(&self) -> (usize, usize, usize) {
        (
            self.compacted.len(),
            self.plans.len(),
            self.session.cache_stats().pages,
        )
    }

    /// Display state (view parameters, layout, overlays).
    pub fn display(&self) -> &DisplayState {
        &self.display
    }

    /// Mutable display state.
    pub fn display_mut(&mut self) -> &mut DisplayState {
        &mut self.display
    }

    /// Take the display state out, e.g. to move it to a UI thread while this core stays on a
    /// document thread.
    ///
    /// The core is left with an empty display state; [`ViewCore::restore_display`] puts it back.
    pub fn take_display(&mut self) -> DisplayState {
        std::mem::take(&mut self.display)
    }

    /// Put a display state back (see [`ViewCore::take_display`]).
    pub fn restore_display(&mut self, display: DisplayState) {
        self.display = display;
    }

    /// Whether a document is open.
    pub fn is_open(&self) -> bool {
        self.session.is_open()
    }

    /// Rebuild the cached page list after a re-layout changed it.
    ///
    /// A flow document is laid out again when the fonts arrive, which can change the page
    /// count and the page sizes. `session.page_sizes()` then disagrees with `display`, whose
    /// slice backs `page_count()` and the page grid; rebuilding it keeps the two in step.
    pub fn refresh_pages(&mut self) -> Result<usize, ReaderError> {
        let page_sizes = self.session.page_sizes()?;
        self.display.reset_for_document(page_sizes);
        Ok(self.page_count())
    }

    /// Page count.
    pub fn page_count(&self) -> usize {
        self.display.page_count()
    }

    /// All page sizes in millimeters.
    pub fn page_sizes(&self) -> &[(f64, f64)] {
        self.display.page_sizes()
    }

    /// Current page.
    pub fn current_page(&self) -> usize {
        self.display.current_page()
    }

    /// Zoom factor.
    pub fn zoom(&self) -> f64 {
        self.display.zoom()
    }

    /// Display mode.
    pub fn mode(&self) -> DisplayMode {
        self.display.mode()
    }

    /// Whether continuous scrolling is enabled.
    pub fn continuous(&self) -> bool {
        self.display.continuous()
    }

    /// Drawable area in CSS px.
    pub fn viewport_css(&self) -> (f64, f64) {
        self.display.viewport_css()
    }

    /// Device pixel ratio.
    pub fn dpr(&self) -> f32 {
        self.display.dpr()
    }

    /// Scroll offset in CSS px (document coordinates).
    pub fn scroll(&self) -> (f64, f64) {
        self.display.scroll()
    }

    /// Content generation (bumped on reopen, re-layout or font updates).
    pub fn generation(&self) -> u64 {
        self.display.generation()
    }

    /// Current view parameters.
    pub fn params(&self) -> ViewParams {
        self.display.params()
    }

    /// Set the drawable area and device pixel ratio.
    pub fn set_viewport(&mut self, viewport_css: (f64, f64), dpr: f32) {
        self.display.set_viewport(viewport_css, dpr);
    }

    /// Set the display mode (fit modes recompute the zoom).
    pub fn set_mode(&mut self, mode: DisplayMode) {
        self.display.set_mode(mode);
    }

    /// Set the zoom manually (switches to Custom mode).
    pub fn set_zoom(&mut self, zoom: f64) {
        self.display.set_zoom(zoom);
    }

    /// Zoom in one step (10%).
    pub fn zoom_in(&mut self) {
        self.display.zoom_in();
    }

    /// Zoom out one step (10%).
    pub fn zoom_out(&mut self) {
        self.display.zoom_out();
    }

    /// Set the current page.
    pub fn set_current_page(&mut self, page: usize) {
        self.display.set_current_page(page);
    }

    /// Turn the page; returns `false` at the boundary.
    pub fn step(&mut self, delta: i32) -> bool {
        self.display.step(delta)
    }

    /// Toggle continuous scrolling.
    pub fn set_continuous(&mut self, continuous: bool) {
        self.display.set_continuous(continuous);
    }

    /// Set the scroll offset (CSS px).
    pub fn set_scroll(&mut self, scroll: (f64, f64)) {
        self.display.set_scroll(scroll);
    }

    /// Add to the scroll offset.
    pub fn scroll_by(&mut self, dx: f64, dy: f64) {
        self.display.scroll_by(dx, dy);
    }

    /// Scroll so that `page` starts at the top of the viewport.
    pub fn scroll_to_page(&mut self, page: usize) {
        self.display.scroll_to_page(page);
    }

    /// Layout at the current position.
    pub fn layout(&mut self) -> &DocumentLayout {
        self.display.layout()
    }

    /// Set search highlights (page millimeter coordinates).
    pub fn set_search_overlays(&mut self, overlays: Vec<PageOverlay>) {
        self.display.set_search_overlays(overlays);
    }

    /// Current search highlights.
    pub fn search_overlays(&self) -> &[PageOverlay] {
        self.display.search_overlays()
    }

    /// Set selection highlights.
    pub fn set_selection_overlays(&mut self, overlays: Vec<PageOverlay>) {
        self.display.set_selection_overlays(overlays);
    }

    /// Current selection highlights.
    pub fn selection_overlays(&self) -> &[PageOverlay] {
        self.display.selection_overlays()
    }

    /// Search and convert hits into highlight rects.
    pub fn search_highlights(&mut self, query: &str) -> Result<Vec<PageOverlay>, ViewError> {
        let (_hits, overlays) = self.search_with_highlights(query)?;
        Ok(overlays)
    }

    /// Search once and return both the hits (for the result list) and highlight rects.
    pub fn search_with_highlights(
        &mut self,
        query: &str,
    ) -> Result<(Vec<SearchHitInfo>, Vec<PageOverlay>), ViewError> {
        let hits = self.session.search(query)?;
        let mut overlays = Vec::with_capacity(hits.len());
        for hit in &hits {
            let (anchor, focus) = search_hit_positions(hit);
            let pages = self.session.selection_rects_between(anchor, focus)?;
            for (page, rects) in pages {
                overlays.push(PageOverlay {
                    page,
                    rects,
                    kind: OverlayKind::SearchHighlight,
                });
            }
        }
        self.display.set_search_overlays(overlays.clone());
        Ok((hits, overlays))
    }

    /// Text selection -> highlight rects.
    pub fn selection_highlights(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<Vec<PageOverlay>, ViewError> {
        let pages = self.session.selection_rects_between(anchor, focus)?;
        let overlays: Vec<PageOverlay> = pages
            .into_iter()
            .map(|(page, rects)| PageOverlay {
                page,
                rects,
                kind: OverlayKind::Selection,
            })
            .collect();
        self.display.set_selection_overlays(overlays.clone());
        Ok(overlays)
    }

    /// Get the page content tree.
    pub fn page(&mut self, index: usize) -> Result<Arc<Page>, ViewError> {
        Ok(self.session.page(index)?)
    }

    /// Set the scene compaction level used for rendering.
    ///
    /// Compaction only affects render copies; text selection, search and export
    /// keep using the original scene.
    pub fn set_compact_level(&mut self, level: CompactLevel) {
        if self.compact_level != level {
            self.compact_level = level;
            self.compacted.clear();
            self.plans.clear();
        }
        self.session.set_compact_level(level);
    }

    /// Current scene compaction level.
    pub fn compact_level(&self) -> CompactLevel {
        self.compact_level
    }

    /// Render copy of a page scene: compacted once, then cached.
    pub fn scene(&mut self, index: usize) -> Result<Arc<Scene>, ViewError> {
        let key = u32::try_from(index).unwrap_or(u32::MAX);
        if let Some(scene) = self.compacted.get(&key) {
            return Ok(Arc::clone(scene));
        }
        let page = self.page(index)?;
        self.record_missing_fonts(&page);
        let options = CompactOptions::for_level(self.compact_level);
        let (scene, _stats) = page.content.compact_with(&options);
        let scene = Arc::new(scene);
        if self.compacted.len() >= COMPACT_CACHE_PAGES {
            self.compacted.clear();
            self.plans.clear();
        }
        self.compacted.insert(key, Arc::clone(&scene));
        Ok(scene)
    }

    /// Names of the fonts that built pages reported as missing.
    ///
    /// The list accumulates across the pages rendered so far, so a UI can offer to load a
    /// substitute after the first page has been built. It is reset when a document is opened.
    pub fn missing_fonts(&self) -> &[String] {
        &self.missing_fonts
    }

    /// Remember the missing-font diagnostics of a page, without duplicates.
    fn record_missing_fonts(&mut self, page: &Page) {
        for diagnostic in &page.content.diagnostics {
            if !matches!(
                diagnostic.code,
                DiagnosticCode::Font | DiagnosticCode::MissingFont
            ) {
                continue;
            }
            let name = missing_font_name(&diagnostic.message);
            if !self.missing_fonts.contains(&name) {
                self.missing_fonts.push(name);
            }
        }
    }

    /// Builds or reuses a render plan from the compacted display scene.
    pub fn page_plan(&mut self, index: usize) -> Result<Arc<RenderPlan>, ViewError> {
        let key = u32::try_from(index).unwrap_or(u32::MAX);
        if let Some(plan) = self.plans.get(&key) {
            return Ok(Arc::clone(plan));
        }
        let scene = self.scene(index)?;
        let plan = Arc::new(RenderPlan::from_scene(&scene));
        if self.plans.len() >= COMPACT_CACHE_PAGES {
            self.plans.clear();
        }
        self.plans.insert(key, Arc::clone(&plan));
        Ok(plan)
    }

    /// Prefetches the parse, compaction and plan of one page.
    ///
    /// Page parsing dominates first-visit latency (roughly 5-200 ms for OFD/PDF
    /// pages) and has to run on the session thread because `Document` is
    /// thread-confined; the compaction and `RenderPlan` build are cheap (about
    /// 1-2 ms). Calling this while the reader is idle therefore hides the parse
    /// behind the user's reading time, and a repeated call hits every cache.
    pub fn prefetch(&mut self, index: usize) -> Result<Arc<RenderPlan>, ViewError> {
        self.page_plan(index)
    }

    /// Whether a page plan is already cached, so rendering it needs no parse.
    pub fn has_page_plan(&self, index: usize) -> bool {
        u32::try_from(index).is_ok_and(|key| self.plans.contains_key(&key))
    }

    /// Hit test in page millimeter coordinates.
    pub fn hit_test(
        &mut self,
        page: usize,
        x: f64,
        y: f64,
    ) -> Result<Option<TextPosition>, ViewError> {
        Ok(self.session.hit_test(page, x, y)?)
    }

    /// Invalidate content (font injection, re-layout); the next frame repaints the viewport.
    pub fn invalidate(&mut self) {
        self.display.invalidate();
        self.compacted.clear();
        self.plans.clear();
        // The scenes are rebuilt from scratch, so the missing-font list is rebuilt with them:
        // after a substitute is registered, a font that now resolves must disappear from it.
        self.missing_fonts.clear();
    }

    /// Set the content generation directly.
    ///
    /// The desktop assigns a new generation range per document so tile URLs from
    /// different documents never collide in the browser cache (same `?g=` means same image).
    pub fn set_generation(&mut self, generation: u64) {
        self.display.set_generation(generation);
        self.compacted.clear();
        self.plans.clear();
    }

    /// Current render DPI (exact value).
    pub fn dpi(&self) -> f64 {
        self.display.dpi()
    }

    /// Viewport size in device pixels.
    pub fn viewport_px(&self) -> (u32, u32) {
        self.display.viewport_px()
    }

    /// Raster parameters of one tile.
    pub fn tile_view(&self, key: TileKey) -> Option<TileView> {
        self.display.tile_view(key)
    }

    /// All tiles of one page that this frame needs (export/preheat).
    pub fn page_tiles(&self, page: usize) -> Vec<TileView> {
        self.display.page_tiles(page)
    }

    /// Build the frame plan.
    pub fn plan(&mut self) -> FramePlan {
        self.display.plan()
    }
}

/// Search helper: convert `ReaderSession::search` results into text position pairs.
pub fn search_hit_positions(hit: &SearchHitInfo) -> (TextPosition, TextPosition) {
    (
        TextPosition {
            page: hit.page,
            item: hit.start_item,
            char_offset: hit.start_char,
        },
        TextPosition {
            page: hit.page,
            item: hit.end_item,
            char_offset: hit.end_char,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_core_has_no_document() {
        let mut core = ViewCore::new();
        assert!(!core.is_open());
        assert_eq!(core.page_count(), 0);
        core.set_viewport((800.0, 600.0), 1.0);
        let plan = core.plan();
        assert!(plan.tiles.is_empty());
    }

    #[test]
    fn opens_markdown_with_hints() {
        let mut core = ViewCore::new();
        let count = core
            .open_bytes_with_hints(
                "# 标题\n\n正文\n".as_bytes().to_vec(),
                None,
                OpenHints {
                    format: Some(crate::SourceFormat::Markdown),
                    ..OpenHints::default()
                },
            )
            .expect("open markdown");
        assert_eq!(count, 1);
        assert_eq!(core.page_sizes().len(), 1);
        assert!(core.page_sizes()[0].0 > 0.0);
    }

    #[test]
    fn view_parameters_go_through_the_display_state() {
        let mut core = ViewCore::new();
        core.set_viewport((800.0, 600.0), 2.0);
        core.set_zoom(2.0);
        assert_eq!(core.mode(), DisplayMode::Custom);
        assert_eq!(core.zoom(), 2.0);
        assert_eq!(core.viewport_px(), (1600, 1200));
        core.scroll_by(0.0, 40.0);
        assert!(core.scroll().1 >= 0.0);
    }

    #[test]
    fn display_state_can_be_moved_out_and_back() {
        let mut core = ViewCore::new();
        core.set_viewport((640.0, 480.0), 1.0);
        core.set_zoom(1.5);
        let display = core.take_display();
        assert_eq!(display.zoom(), 1.5);
        assert_eq!(core.page_count(), 0);
        core.restore_display(display);
        assert_eq!(core.zoom(), 1.5);
    }
}

/// Font name carried by a missing-font diagnostic.
///
/// The diagnostic messages are written for logs, so the name is recovered from the known
/// shapes; anything else is kept verbatim rather than dropped.
fn missing_font_name(message: &str) -> String {
    let mut text = message;
    for prefix in ["PDF font missing: ", "text skipped: font "] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.strip_suffix(" could not be loaded").unwrap_or(rest);
            break;
        }
    }
    strip_subset_prefix(text.trim())
}

/// Drop the six-letter subset tag PDF producers put in front of an embedded font name.
fn strip_subset_prefix(name: &str) -> String {
    let bytes = name.as_bytes();
    if bytes.len() > 7
        && bytes[6] == b'+'
        && bytes[..6]
            .iter()
            .all(|byte| byte.is_ascii_uppercase() && byte.is_ascii_alphabetic())
    {
        return name[7..].to_string();
    }
    name.to_string()
}

#[cfg(test)]
mod missing_font_tests {
    use super::{ViewCore, missing_font_name, strip_subset_prefix};

    #[test]
    fn invalidate_drops_the_recorded_names() {
        let mut core = ViewCore::new();
        core.missing_fonts.push("Songti".to_owned());
        assert_eq!(core.missing_fonts(), ["Songti"]);
        core.invalidate();
        assert!(core.missing_fonts().is_empty());
    }

    #[test]
    fn missing_font_names_are_recovered_from_diagnostics() {
        assert_eq!(
            missing_font_name("PDF font missing: ABCDEF+Songti"),
            "Songti"
        );
        assert_eq!(
            missing_font_name("text skipped: font Courier could not be loaded"),
            "Courier"
        );
        assert_eq!(
            missing_font_name("3 characters are missing glyphs in the current font"),
            "3 characters are missing glyphs in the current font"
        );
    }

    #[test]
    fn subset_prefixes_need_six_uppercase_letters() {
        assert_eq!(strip_subset_prefix("ABCDEF+Song"), "Song");
        assert_eq!(strip_subset_prefix("ABCDE+Song"), "ABCDE+Song");
        assert_eq!(strip_subset_prefix("abcdef+Song"), "abcdef+Song");
        assert_eq!(strip_subset_prefix("Songti"), "Songti");
    }
}
