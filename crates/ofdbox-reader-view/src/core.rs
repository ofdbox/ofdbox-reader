//! Display core: the host UI supplies view parameters and the core reports what to draw and what is dirty.
//!
//! It depends on no UI framework, touches no JS/DOM and owns no canvas:
//! - Web / desktop-webview: a presenter uploads via canvas2d or a custom protocol;
//! - Future native: a presenter hands tile textures to the UI framework.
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

use ofdbox_folio::ir::{CompactLevel, CompactOptions, Page, Rect, Scene, TextPosition};
use ofdbox_folio::render::RenderPlan;

/// Maximum number of compacted page scenes kept per view.
const COMPACT_CACHE_PAGES: usize = 8;
use ofdbox_reader_core::{ReaderError, ReaderSession, SearchHitInfo};

use crate::frame::{DirtyRect, FramePlan, OverlayKind, OverlayRect, PageOverlay, merge_dirty};
use crate::geometry::{
    DisplayMode, PX_PER_MM, clamp_zoom, dpi_bucket, dpi_for_zoom, page_device_size, zoom_for_mode,
};
use crate::layout::{DocumentLayout, PAGE_GAP_PX};
use crate::raster::{TileView, tile_views_for_page};
use crate::tiles::{TILE_PX, TileKey, TilePlacement, tile_range, tile_size};

/// View parameters (set by the UI whenever they change).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewParams {
    /// Drawable area size in CSS px.
    pub viewport_css: (f64, f64),
    /// Device pixel ratio.
    pub dpr: f32,
    /// Zoom factor.
    pub zoom: f64,
    /// Display mode.
    pub mode: DisplayMode,
}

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

#[derive(Clone)]
struct PrevFrame {
    viewport_css: (f64, f64),
    dpr: f32,
    zoom: f64,
    dpi: u32,
    current: usize,
    continuous: bool,
    scroll: (f64, f64),
    layout_sig: (usize, u64, u64),
    overlays: Vec<OverlayRect>,
}

/// Display core.
pub struct ViewCore {
    session: ReaderSession,
    page_sizes: Vec<(f64, f64)>,
    current: usize,
    zoom: f64,
    mode: DisplayMode,
    continuous: bool,
    viewport_css: (f64, f64),
    dpr: f32,
    scroll: (f64, f64),
    search_overlays: Vec<PageOverlay>,
    selection_overlays: Vec<PageOverlay>,
    generation: u64,
    layout: Option<DocumentLayout>,
    prev: Option<PrevFrame>,
    compact_level: CompactLevel,
    compacted: HashMap<u32, Arc<Scene>>,
    plans: HashMap<u32, Arc<RenderPlan>>,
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
            page_sizes: Vec::new(),
            current: 0,
            zoom: 1.0,
            mode: DisplayMode::FitWidth,
            continuous: false,
            viewport_css: (1.0, 1.0),
            dpr: 1.0,
            scroll: (0.0, 0.0),
            search_overlays: Vec::new(),
            selection_overlays: Vec::new(),
            generation: 0,
            layout: None,
            prev: None,
            compact_level: CompactLevel::Safe,
            compacted: HashMap::new(),
            plans: HashMap::new(),
        }
    }

    /// Open a document and return the page count.
    pub fn open_bytes(&mut self, bytes: Vec<u8>) -> Result<usize, ViewError> {
        let count = self.session.open_bytes(bytes)?;
        self.session.set_compact_level(self.compact_level);
        self.page_sizes = self.session.page_sizes()?;
        self.current = 0;
        self.scroll = (0.0, 0.0);
        self.search_overlays.clear();
        self.selection_overlays.clear();
        self.invalidate();
        Ok(count)
    }

    /// Open an encrypted document with a password and return the page count.
    pub fn open_bytes_with_password(
        &mut self,
        bytes: Vec<u8>,
        password: Option<&str>,
    ) -> Result<usize, ViewError> {
        let count = self.session.open_bytes_with_password(bytes, password)?;
        self.session.set_compact_level(self.compact_level);
        self.page_sizes = self.session.page_sizes()?;
        self.current = 0;
        self.scroll = (0.0, 0.0);
        self.search_overlays.clear();
        self.selection_overlays.clear();
        self.invalidate();
        Ok(count)
    }

    /// Open a document with fonts already injected (DOCX layout needs them up front).
    pub fn open_bytes_with_fonts(
        &mut self,
        bytes: Vec<u8>,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) -> Result<usize, ViewError> {
        let count = self
            .session
            .open_bytes_with_fonts(bytes, None, fonts, fallback)?;
        self.session.set_compact_level(self.compact_level);
        self.page_sizes = self.session.page_sizes()?;
        self.current = 0;
        self.scroll = (0.0, 0.0);
        self.search_overlays.clear();
        self.selection_overlays.clear();
        self.invalidate();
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

    /// Whether a document is open.
    pub fn is_open(&self) -> bool {
        self.session.is_open()
    }

    /// Page count.
    pub fn page_count(&self) -> usize {
        self.page_sizes.len()
    }

    /// All page sizes in millimeters.
    pub fn page_sizes(&self) -> &[(f64, f64)] {
        &self.page_sizes
    }

    /// Current page.
    pub fn current_page(&self) -> usize {
        self.current
    }

    /// Zoom factor.
    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    /// Display mode.
    pub fn mode(&self) -> DisplayMode {
        self.mode
    }

    /// Whether continuous scrolling is enabled.
    pub fn continuous(&self) -> bool {
        self.continuous
    }

    /// Drawable area in CSS px.
    pub fn viewport_css(&self) -> (f64, f64) {
        self.viewport_css
    }

    /// Device pixel ratio.
    pub fn dpr(&self) -> f32 {
        self.dpr
    }

    /// Scroll offset in CSS px (document coordinates).
    pub fn scroll(&self) -> (f64, f64) {
        self.scroll
    }

    /// Content generation (bumped on reopen, re-layout or font updates).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Current view parameters.
    pub fn params(&self) -> ViewParams {
        ViewParams {
            viewport_css: self.viewport_css,
            dpr: self.dpr,
            zoom: self.zoom,
            mode: self.mode,
        }
    }

    /// Set the drawable area and device pixel ratio.
    pub fn set_viewport(&mut self, viewport_css: (f64, f64), dpr: f32) {
        let viewport = (
            if viewport_css.0.is_finite() {
                viewport_css.0.max(1.0)
            } else {
                1.0
            },
            if viewport_css.1.is_finite() {
                viewport_css.1.max(1.0)
            } else {
                1.0
            },
        );
        let dpr = if dpr.is_finite() && dpr > 0.0 {
            dpr.clamp(0.25, 8.0)
        } else {
            1.0
        };
        if viewport == self.viewport_css && dpr == self.dpr {
            return;
        }
        self.viewport_css = viewport;
        self.dpr = dpr;
        self.layout = None;
        if self.mode.is_fit() {
            self.zoom = clamp_zoom(zoom_for_mode(
                self.mode,
                self.viewport_css,
                &self.page_sizes,
                self.current,
                self.zoom,
            ));
        }
        self.clamp_scroll();
    }

    /// Set the display mode (fit modes recompute the zoom).
    pub fn set_mode(&mut self, mode: DisplayMode) {
        self.mode = mode;
        if mode.is_fit() {
            self.zoom = clamp_zoom(zoom_for_mode(
                mode,
                self.viewport_css,
                &self.page_sizes,
                self.current,
                self.zoom,
            ));
        }
        self.layout = None;
        self.clamp_scroll();
    }

    /// Set the zoom manually (switches to Custom mode).
    pub fn set_zoom(&mut self, zoom: f64) {
        self.zoom = clamp_zoom(zoom);
        self.mode = DisplayMode::Custom;
        self.layout = None;
        self.clamp_scroll();
    }

    /// Zoom in one step (10%).
    pub fn zoom_in(&mut self) {
        self.set_zoom(((self.zoom + 0.1) * 10.0).round() / 10.0);
    }

    /// Zoom out one step (10%).
    pub fn zoom_out(&mut self) {
        self.set_zoom(((self.zoom - 0.1) * 10.0).round() / 10.0);
    }

    /// Set the current page.
    pub fn set_current_page(&mut self, page: usize) {
        if page >= self.page_count() || page == self.current {
            return;
        }
        self.current = page;
        self.scroll = (0.0, 0.0);
        self.layout = None;
        if self.mode.is_fit() {
            self.zoom = clamp_zoom(zoom_for_mode(
                self.mode,
                self.viewport_css,
                &self.page_sizes,
                self.current,
                self.zoom,
            ));
        }
    }

    /// Turn the page; returns `false` at the boundary.
    pub fn step(&mut self, delta: i32) -> bool {
        let target = self.current as i64 + i64::from(delta);
        if target < 0 || target >= self.page_count() as i64 {
            return false;
        }
        self.set_current_page(target as usize);
        true
    }

    /// Toggle continuous scrolling.
    pub fn set_continuous(&mut self, continuous: bool) {
        if self.continuous == continuous {
            return;
        }
        self.continuous = continuous;
        self.scroll = (0.0, 0.0);
        self.layout = None;
    }

    /// Set the scroll offset (CSS px).
    pub fn set_scroll(&mut self, scroll: (f64, f64)) {
        self.scroll = scroll;
        self.clamp_scroll();
    }

    /// Add to the scroll offset.
    pub fn scroll_by(&mut self, dx: f64, dy: f64) {
        self.set_scroll((self.scroll.0 + dx, self.scroll.1 + dy));
    }

    /// Layout at the current position.
    pub fn layout(&mut self) -> &DocumentLayout {
        if self.layout.is_none() {
            let layout = if self.continuous {
                DocumentLayout::continuous(
                    &self.page_sizes,
                    self.zoom,
                    PAGE_GAP_PX,
                    self.viewport_css,
                )
            } else {
                DocumentLayout::single(&self.page_sizes, self.current, self.zoom, self.viewport_css)
            };
            self.scroll = layout.clamp_scroll(self.scroll, self.viewport_css);
            self.layout = Some(layout);
        }
        self.layout.as_ref().expect("layout set")
    }

    /// Set search highlights (page millimeter coordinates).
    pub fn set_search_overlays(&mut self, overlays: Vec<PageOverlay>) {
        self.search_overlays = overlays;
    }

    /// Current search highlights.
    pub fn search_overlays(&self) -> &[PageOverlay] {
        &self.search_overlays
    }

    /// Set selection highlights.
    pub fn set_selection_overlays(&mut self, overlays: Vec<PageOverlay>) {
        self.selection_overlays = overlays;
    }

    /// Current selection highlights.
    pub fn selection_overlays(&self) -> &[PageOverlay] {
        &self.selection_overlays
    }

    /// Search and convert hits into highlight rects.
    pub fn search_highlights(&mut self, query: &str) -> Result<Vec<PageOverlay>, ViewError> {
        let hits = self.session.search(query)?;
        let mut overlays = Vec::with_capacity(hits.len());
        for hit in hits {
            let anchor = TextPosition {
                page: hit.page,
                item: hit.start_item,
                char_offset: hit.start_char,
            };
            let focus = TextPosition {
                page: hit.page,
                item: hit.end_item,
                char_offset: hit.end_char,
            };
            let pages = self.session.selection_rects_between(anchor, focus)?;
            for (page, rects) in pages {
                overlays.push(PageOverlay {
                    page,
                    rects,
                    kind: OverlayKind::SearchHighlight,
                });
            }
        }
        self.search_overlays = overlays.clone();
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
            let anchor = TextPosition {
                page: hit.page,
                item: hit.start_item,
                char_offset: hit.start_char,
            };
            let focus = TextPosition {
                page: hit.page,
                item: hit.end_item,
                char_offset: hit.end_char,
            };
            let pages = self.session.selection_rects_between(anchor, focus)?;
            for (page, rects) in pages {
                overlays.push(PageOverlay {
                    page,
                    rects,
                    kind: OverlayKind::SearchHighlight,
                });
            }
        }
        self.search_overlays = overlays.clone();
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
        self.selection_overlays = overlays.clone();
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
        self.generation = self.generation.wrapping_add(1);
        self.compacted.clear();
        self.plans.clear();
        self.layout = None;
        self.prev = None;
    }

    /// Set the content generation directly.
    ///
    /// The desktop assigns a new generation range per document so tile URLs from
    /// different documents never collide in the browser cache (same `?g=` means same image).
    pub fn set_generation(&mut self, generation: u64) {
        self.generation = generation;
        self.compacted.clear();
        self.prev = None;
    }

    /// Current render DPI (exact value).
    pub fn dpi(&self) -> f64 {
        dpi_for_zoom(self.zoom, self.dpr)
    }

    /// Viewport size in device pixels.
    pub fn viewport_px(&self) -> (u32, u32) {
        let dpr = f64::from(self.dpr);
        (
            (self.viewport_css.0 * dpr).round().max(1.0) as u32,
            (self.viewport_css.1 * dpr).round().max(1.0) as u32,
        )
    }

    /// Raster parameters of one tile.
    pub fn tile_view(&self, key: TileKey) -> Option<TileView> {
        let page_mm = *self.page_sizes.get(key.page as usize)?;
        let dpi = f64::from(key.dpi);
        let device = page_device_size(page_mm, dpi);
        if key.col * TILE_PX >= device.0 || key.row * TILE_PX >= device.1 {
            return None;
        }
        Some(TileView {
            key,
            size_px: tile_size(device, key.col, key.row),
            origin_px: (f64::from(key.col * TILE_PX), f64::from(key.row * TILE_PX)),
            dpi,
        })
    }

    /// All tiles of one page that this frame needs (export/preheat).
    pub fn page_tiles(&self, page: usize) -> Vec<TileView> {
        let Some(page_mm) = self.page_sizes.get(page).copied() else {
            return Vec::new();
        };
        let dpi = f64::from(dpi_bucket(self.dpi()));
        tile_views_for_page(page, page_mm, dpi)
    }

    /// Build the frame plan.
    pub fn plan(&mut self) -> FramePlan {
        let viewport_px = self.viewport_px();
        // Without a document, do not invent tiles; return a full-viewport dirty rect to clear.
        if self.page_sizes.is_empty() {
            let dirty = DirtyRect::new(0, 0, viewport_px.0, viewport_px.1)
                .map(|rect| vec![rect])
                .unwrap_or_default();
            self.prev = None;
            return FramePlan {
                viewport_px,
                dpr: self.dpr,
                zoom: self.zoom,
                dpi: self.dpi(),
                layout: DocumentLayout::single(&[], 0, self.zoom, self.viewport_css),
                tiles: Vec::new(),
                placements: Vec::new(),
                overlays: Vec::new(),
                dirty,
                generation: self.generation,
            };
        }
        let layout = self.layout().clone();
        let dpi_exact = self.dpi();
        let bucket = dpi_bucket(dpi_exact);
        let device = f64::from(self.dpr);
        let mut placements = Vec::new();
        let mut tiles = Vec::new();

        for slot in &layout.slots {
            let page_mm = self
                .page_sizes
                .get(slot.page)
                .copied()
                .unwrap_or((210.0, 297.0));
            let Some((visible_x0, visible_y0, visible_x1, visible_y1)) =
                slot.visible_local(self.scroll, self.viewport_css)
            else {
                continue;
            };
            let dpi = f64::from(bucket);
            let page_device = page_device_size(page_mm, dpi);
            let origin_x = ((slot.left_px - self.scroll.0) * device).round();
            let origin_y = ((slot.top_px - self.scroll.1) * device).round();
            let px0 = (visible_x0 * device).floor().max(0.0) as u32;
            let py0 = (visible_y0 * device).floor().max(0.0) as u32;
            let px1 = ((visible_x1 * device).ceil().max(0.0) as u32).min(page_device.0);
            let py1 = ((visible_y1 * device).ceil().max(0.0) as u32).min(page_device.1);
            let Some((col0, col1, row0, row1)) = tile_range(page_device, (px0, py0, px1, py1))
            else {
                continue;
            };
            for row in row0..=row1 {
                for col in col0..=col1 {
                    let size = tile_size(page_device, col, row);
                    let x = (origin_x + f64::from(col * TILE_PX)).round() as i32;
                    let y = (origin_y + f64::from(row * TILE_PX)).round() as i32;
                    let placement = TilePlacement {
                        key: TileKey::new(slot.page, bucket, col, row),
                        x,
                        y,
                        width: size.0,
                        height: size.1,
                    };
                    if placement.visible(viewport_px) {
                        tiles.push(placement.key);
                        placements.push(placement);
                    }
                }
            }
        }

        let overlays = self.build_overlays(&layout, device);
        let dirty = self.compute_dirty(viewport_px, bucket, &layout, &overlays);
        self.prev = Some(PrevFrame {
            viewport_css: self.viewport_css,
            dpr: self.dpr,
            zoom: self.zoom,
            dpi: bucket,
            current: self.current,
            continuous: self.continuous,
            scroll: self.scroll,
            layout_sig: self.layout_signature(&layout),
            overlays: overlays.clone(),
        });

        FramePlan {
            viewport_px,
            dpr: self.dpr,
            zoom: self.zoom,
            dpi: f64::from(bucket),
            layout,
            tiles,
            placements,
            overlays,
            dirty,
            generation: self.generation,
        }
    }

    fn clamp_scroll(&mut self) {
        if let Some(layout) = &self.layout {
            self.scroll = layout.clamp_scroll(self.scroll, self.viewport_css);
        } else {
            // Before the layout exists, treat scroll as zero; clamp once layout() is ready.
            self.scroll.0 = self.scroll.0.max(0.0);
            self.scroll.1 = self.scroll.1.max(0.0);
        }
    }

    fn layout_signature(&self, layout: &DocumentLayout) -> (usize, u64, u64) {
        (
            layout.slots.len(),
            (layout.total_height_px * 16.0) as u64,
            (layout.max_width_px * 16.0) as u64,
        )
    }

    fn build_overlays(&self, layout: &DocumentLayout, device: f64) -> Vec<OverlayRect> {
        let mut overlays = Vec::new();
        let scale_mm = PX_PER_MM * self.zoom * device;
        for overlay in self
            .selection_overlays
            .iter()
            .chain(self.search_overlays.iter())
        {
            let Some(slot) = layout.slots.iter().find(|slot| slot.page == overlay.page) else {
                continue;
            };
            let color = match overlay.kind {
                OverlayKind::SearchHighlight => [255, 214, 64, 90],
                OverlayKind::Selection => [91, 157, 255, 110],
            };
            let origin_x = (slot.left_px - self.scroll.0) * device;
            let origin_y = (slot.top_px - self.scroll.1) * device;
            for rect in &overlay.rects {
                overlays.push(OverlayRect {
                    x: origin_x + rect.x * scale_mm,
                    y: origin_y + rect.y * scale_mm,
                    width: (rect.width * scale_mm).max(0.5),
                    height: (rect.height * scale_mm).max(0.5),
                    color,
                    kind: overlay.kind,
                });
            }
        }
        overlays
    }

    fn compute_dirty(
        &self,
        viewport_px: (u32, u32),
        dpi: u32,
        layout: &DocumentLayout,
        overlays: &[OverlayRect],
    ) -> Vec<DirtyRect> {
        let dpr = f64::from(self.dpr);
        let full = DirtyRect::new(0, 0, viewport_px.0, viewport_px.1)
            .map(|rect| vec![rect])
            .unwrap_or_default();
        let Some(prev) = &self.prev else {
            return full;
        };
        let layout_changed = prev.current != self.current
            || prev.continuous != self.continuous
            || prev.zoom != self.zoom
            || prev.viewport_css != self.viewport_css
            || prev.dpr != self.dpr
            || prev.dpi != dpi
            || prev.layout_sig != self.layout_signature(layout);
        if layout_changed {
            return full;
        }

        let mut dirty = Vec::new();
        let (ox, oy) = prev.scroll;
        let (nx, ny) = self.scroll;
        let (width, height) = self.viewport_css;
        let push_css = |dirty: &mut Vec<DirtyRect>, x: f64, y: f64, w: f64, h: f64| {
            let x = (x - nx) * dpr;
            let y = (y - ny) * dpr;
            if let Some(rect) = DirtyRect::new(
                x.round() as i32,
                y.round() as i32,
                (w * dpr).round() as u32,
                (h * dpr).round() as u32,
            ) {
                dirty.push(rect);
            }
        };
        if ny > oy {
            push_css(&mut dirty, nx, oy + height, width, ny - oy);
        } else if ny < oy {
            push_css(&mut dirty, nx, ny, width, oy - ny);
        }
        if nx > ox {
            push_css(&mut dirty, ox + width, ny, nx - ox, height);
        } else if nx < ox {
            push_css(&mut dirty, nx, ny, ox - nx, height);
        }

        if prev.overlays != overlays {
            for overlay in prev.overlays.iter().chain(overlays.iter()) {
                if let Some(rect) = overlay.dirty() {
                    dirty.push(rect);
                }
            }
        }

        merge_dirty(dirty, viewport_px)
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

/// Convert a page millimeter rect into a view overlay (for custom UI highlights).
pub fn overlay_from_rects(page: usize, rects: Vec<Rect>, kind: OverlayKind) -> PageOverlay {
    PageOverlay { page, rects, kind }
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
    fn tile_view_matches_page_geometry() {
        let mut core = ViewCore::new();
        core.page_sizes = vec![(210.0, 297.0)];
        core.set_viewport((800.0, 600.0), 1.0);
        let view = core.tile_view(TileKey::new(0, 96, 0, 0)).expect("tile");
        assert_eq!(view.size_px, (512, 512));
        assert_eq!(view.origin_px, (0.0, 0.0));
        let last = core
            .tile_view(TileKey::new(0, 96, 1, 2))
            .expect("last tile");
        assert_eq!(last.size_px, (282, 99));
    }

    #[test]
    fn plan_first_frame_is_full_dirty() {
        let mut core = ViewCore::new();
        core.page_sizes = vec![(210.0, 297.0)];
        core.set_viewport((800.0, 600.0), 1.0);
        core.set_zoom(1.0);
        let plan = core.plan();
        assert_eq!(plan.dirty.len(), 1);
        assert_eq!((plan.dirty[0].x, plan.dirty[0].y), (0, 0));
        assert_eq!((plan.dirty[0].width, plan.dirty[0].height), (800, 600));
        assert!(!plan.tiles.is_empty());
    }

    #[test]
    fn scroll_produces_exposed_strips_only() {
        let mut core = ViewCore::new();
        core.page_sizes = vec![(210.0, 297.0)];
        core.set_viewport((800.0, 600.0), 1.0);
        core.set_zoom(4.0); // the page is much larger than the viewport, so it scrolls
        let _ = core.plan();
        core.scroll_by(0.0, 100.0);
        let plan = core.plan();
        assert_eq!(
            plan.dirty.len(),
            1,
            "pure vertical scroll should only expose the bottom strip"
        );
        assert_eq!(plan.dirty[0].y, 500);
        assert_eq!(plan.dirty[0].height, 100);
    }

    #[test]
    fn zoom_change_invalidates_whole_viewport() {
        let mut core = ViewCore::new();
        core.page_sizes = vec![(210.0, 297.0)];
        core.set_viewport((800.0, 600.0), 1.0);
        let _ = core.plan();
        core.set_zoom(2.0);
        let plan = core.plan();
        assert_eq!(plan.dirty.len(), 1);
        assert_eq!(plan.dirty[0].height, 600);
    }

    #[test]
    fn continuous_plan_spans_multiple_pages() {
        let mut core = ViewCore::new();
        core.page_sizes = vec![(210.0, 100.0), (210.0, 100.0)];
        core.set_viewport((800.0, 1200.0), 1.0);
        core.set_continuous(true);
        core.set_zoom(1.0);
        let plan = core.plan();
        let pages: Vec<u32> = plan.tiles.iter().map(|key| key.page).collect();
        assert!(
            pages.contains(&0),
            "the first page should be planned: {pages:?}"
        );
        assert!(
            pages.contains(&1),
            "the second page should be planned: {pages:?}"
        );
        assert_eq!(plan.layout.slots.len(), 2);
    }

    #[test]
    fn search_overlay_change_only_dirties_overlay_area() {
        let mut core = ViewCore::new();
        core.page_sizes = vec![(210.0, 297.0)];
        core.set_viewport((800.0, 600.0), 1.0);
        core.set_zoom(1.0);
        let _ = core.plan();
        core.set_search_overlays(vec![PageOverlay {
            page: 0,
            rects: vec![Rect::new(10.0, 10.0, 20.0, 8.0)],
            kind: OverlayKind::SearchHighlight,
        }]);
        let plan = core.plan();
        assert_eq!(plan.overlays.len(), 1);
        assert!(!plan.dirty.is_empty());
        let dirty_area: u64 = plan
            .dirty
            .iter()
            .map(|rect| u64::from(rect.width) * u64::from(rect.height))
            .sum();
        assert!(
            dirty_area < u64::from(plan.viewport_px.0) * u64::from(plan.viewport_px.1),
            "only the overlay area should repaint, actual dirty area {dirty_area}"
        );
    }

    #[test]
    fn thumbnail_size_respects_max_dimension_unavailable_without_document() {
        // Thumbnails need document content; this only checks the no-document entry does not panic.
        let mut core = ViewCore::new();
        core.set_viewport((400.0, 300.0), 1.0);
        assert!(core.page_tiles(0).is_empty());
    }
}
