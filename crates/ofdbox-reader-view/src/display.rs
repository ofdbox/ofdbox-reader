//! Display state and frame planning, independent of the document session.
//!
//! [`DisplayState`] owns everything the host UI drives - viewport, DPR, zoom, display mode, scroll,
//! current page, search/selection overlays - and turns them into a [`FramePlan`] (tiles,
//! placements, overlays, dirty rects). It is plain data and implements `Send`, so a UI thread can
//! own it while document parsing stays on a worker thread (see [`crate::ViewCore`] for the
//! combined convenience wrapper).
//!
//! Typical usage:
//! ```ignore
//! let mut display = DisplayState::new();
//! display.set_page_sizes(page_sizes);
//! display.set_viewport((1280.0, 800.0), 2.0);
//! display.set_mode(DisplayMode::FitWidth);
//! let plan = display.plan(); // tile list + dirty rects + overlays
//! ```

use ofdbox_folio::ir::Rect;

use crate::frame::{DirtyRect, FramePlan, OverlayKind, OverlayRect, PageOverlay, merge_dirty};
use crate::geometry::{
    DisplayMode, PX_PER_MM, clamp_zoom, dpi_bucket, dpi_for_zoom, page_device_size, zoom_for_mode,
};
use crate::layout::{CONTENT_PAD_X_PX, CONTENT_PAD_Y_PX, DocumentLayout, PAGE_GAP_PX};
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

/// View state plus the frame planning derived from it.
pub struct DisplayState {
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
}

impl Default for DisplayState {
    fn default() -> Self {
        Self::new()
    }
}

impl DisplayState {
    /// Create an empty display state (no document).
    pub fn new() -> Self {
        Self {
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
        }
    }

    /// Reset for a newly opened document: page sizes, first page, scroll and overlays.
    ///
    /// The UI obtains the sizes from the document thread (`ReaderSession::page_sizes`), so this is
    /// also the hand-off point between the two.
    pub fn reset_for_document(&mut self, page_sizes: Vec<(f64, f64)>) {
        self.page_sizes = page_sizes;
        self.current = 0;
        self.scroll = (0.0, 0.0);
        self.search_overlays.clear();
        self.selection_overlays.clear();
        self.invalidate();
    }

    /// Replace the page size table (e.g. after a re-layout) without resetting the view.
    pub fn set_page_sizes(&mut self, page_sizes: Vec<(f64, f64)>) {
        self.page_sizes = page_sizes;
        self.layout = None;
    }

    /// All page sizes in millimeters.
    pub fn page_sizes(&self) -> &[(f64, f64)] {
        &self.page_sizes
    }

    /// Page count.
    pub fn page_count(&self) -> usize {
        self.page_sizes.len()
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
        self.resolve_mode_zoom();
        self.clamp_scroll();
    }

    /// Set the display mode (fit modes and actual size recompute the zoom).
    pub fn set_mode(&mut self, mode: DisplayMode) {
        self.mode = mode;
        self.resolve_mode_zoom();
        self.layout = None;
        self.clamp_scroll();
    }

    /// Resolve the zoom for modes that derive it from the viewport.
    ///
    /// Fit modes compute it from the page table, and `ActualSize` is fixed at 100%: selecting it
    /// must reset a manual zoom (previously it kept the previous factor, so "1:1" did nothing
    /// once the user had zoomed).
    fn resolve_mode_zoom(&mut self) {
        if self.mode.is_fit() || self.mode == DisplayMode::ActualSize {
            self.zoom = clamp_zoom(zoom_for_mode(
                self.mode,
                self.fit_viewport(),
                &self.page_sizes,
                self.current,
                self.zoom,
            ));
        }
    }

    /// Viewport available to the page itself: the document margins are subtracted so a fit mode
    /// really fits and never needs scrolling.
    fn fit_viewport(&self) -> (f64, f64) {
        (
            (self.viewport_css.0 - 2.0 * CONTENT_PAD_X_PX).max(1.0),
            (self.viewport_css.1 - 2.0 * CONTENT_PAD_Y_PX).max(1.0),
        )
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
        self.resolve_mode_zoom();
    }

    /// Note which page the viewport currently shows without changing the scroll offset.
    ///
    /// Continuous mode lets the user scroll freely, so the "current" page is derived from the
    /// viewport center (status bar, prefetch target, thumbnail highlight) instead of the other
    /// way around. In single-page mode this is a no-op wrapper around [`Self::set_current_page`].
    pub fn note_visible_page(&mut self, page: usize) {
        if page >= self.page_count() {
            return;
        }
        if self.continuous {
            // The continuous layout does not depend on `current`, and scrolling must not be
            // reset, so only the stored page changes.
            self.current = page;
        } else {
            self.set_current_page(page);
        }
    }

    /// Page whose slot contains the viewport center (continuous mode status).
    pub fn visible_page_at_center(&mut self) -> usize {
        let center_y = self.scroll.1 + self.viewport_css.1 * 0.5;
        let layout = self.layout();
        for slot in &layout.slots {
            if center_y >= slot.top_px && center_y < slot.bottom_px() {
                return slot.page;
            }
        }
        layout.slots.first().map(|slot| slot.page).unwrap_or(0)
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

    /// Invalidate content (font injection, re-layout); the next frame repaints the viewport.
    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.layout = None;
        self.prev = None;
    }

    /// Set the content generation directly.
    ///
    /// A host UI assigns a new generation range per document so tile URLs from different
    /// documents never collide in a browser cache (same `?g=` means same image).
    pub fn set_generation(&mut self, generation: u64) {
        self.generation = generation;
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

    /// Page slot of one page in the current layout (for "scroll to page").
    pub fn slot_of(&mut self, page: usize) -> Option<crate::layout::PageSlot> {
        self.layout()
            .slots
            .iter()
            .find(|slot| slot.page == page)
            .copied()
    }

    /// Scroll so that `page` starts at the top of the viewport (continuous mode).
    pub fn scroll_to_page(&mut self, page: usize) {
        if let Some(slot) = self.slot_of(page) {
            self.set_scroll((0.0, slot.top_px));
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

/// Convert a page millimeter rect into a view overlay (for custom UI highlights).
pub fn overlay_from_rects(page: usize, rects: Vec<Rect>, kind: OverlayKind) -> PageOverlay {
    PageOverlay { page, rects, kind }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_display_state_has_no_document() {
        let mut display = DisplayState::new();
        assert_eq!(display.page_count(), 0);
        display.set_viewport((800.0, 600.0), 1.0);
        let plan = display.plan();
        assert!(plan.tiles.is_empty());
        assert_eq!(plan.dirty.len(), 1);
    }

    #[test]
    fn tile_view_matches_page_geometry() {
        let mut display = DisplayState::new();
        display.set_page_sizes(vec![(210.0, 297.0)]);
        display.set_viewport((800.0, 600.0), 1.0);
        let view = display.tile_view(TileKey::new(0, 96, 0, 0)).expect("tile");
        assert_eq!(view.size_px, (512, 512));
        assert_eq!(view.origin_px, (0.0, 0.0));
        let last = display
            .tile_view(TileKey::new(0, 96, 1, 2))
            .expect("last tile");
        assert_eq!(last.size_px, (282, 99));
    }

    #[test]
    fn plan_first_frame_is_full_dirty() {
        let mut display = DisplayState::new();
        display.set_page_sizes(vec![(210.0, 297.0)]);
        display.set_viewport((800.0, 600.0), 1.0);
        display.set_zoom(1.0);
        let plan = display.plan();
        assert_eq!(plan.dirty.len(), 1);
        assert_eq!((plan.dirty[0].x, plan.dirty[0].y), (0, 0));
        assert_eq!((plan.dirty[0].width, plan.dirty[0].height), (800, 600));
        assert!(!plan.tiles.is_empty());
    }

    #[test]
    fn scroll_produces_exposed_strips_only() {
        let mut display = DisplayState::new();
        display.set_page_sizes(vec![(210.0, 297.0)]);
        display.set_viewport((800.0, 600.0), 1.0);
        display.set_zoom(4.0); // the page is much larger than the viewport, so it scrolls
        let _ = display.plan();
        display.scroll_by(0.0, 100.0);
        let plan = display.plan();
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
        let mut display = DisplayState::new();
        display.set_page_sizes(vec![(210.0, 297.0)]);
        display.set_viewport((800.0, 600.0), 1.0);
        let _ = display.plan();
        display.set_zoom(2.0);
        let plan = display.plan();
        assert_eq!(plan.dirty.len(), 1);
        assert_eq!(plan.dirty[0].height, 600);
    }

    #[test]
    fn continuous_plan_spans_multiple_pages() {
        let mut display = DisplayState::new();
        display.set_page_sizes(vec![(210.0, 100.0), (210.0, 100.0)]);
        display.set_viewport((800.0, 1200.0), 1.0);
        display.set_continuous(true);
        display.set_zoom(1.0);
        let plan = display.plan();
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
        let mut display = DisplayState::new();
        display.set_page_sizes(vec![(210.0, 297.0)]);
        display.set_viewport((800.0, 600.0), 1.0);
        display.set_zoom(1.0);
        let _ = display.plan();
        display.set_search_overlays(vec![PageOverlay {
            page: 0,
            rects: vec![Rect::new(10.0, 10.0, 20.0, 8.0)],
            kind: OverlayKind::SearchHighlight,
        }]);
        let plan = display.plan();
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
    fn display_state_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<DisplayState>();
    }

    #[test]
    fn page_tiles_requires_a_document() {
        let mut display = DisplayState::new();
        display.set_viewport((400.0, 300.0), 1.0);
        assert!(display.page_tiles(0).is_empty());
    }

    #[test]
    fn continuous_visible_page_follows_the_viewport_center() {
        let mut display = DisplayState::new();
        display.set_page_sizes(vec![(210.0, 100.0), (210.0, 100.0)]);
        display.set_viewport((800.0, 300.0), 1.0);
        display.set_continuous(true);
        display.set_zoom(1.0);
        let _ = display.plan();
        assert_eq!(display.visible_page_at_center(), 0);
        display.set_scroll((0.0, 500.0));
        let _ = display.plan();
        assert_eq!(display.visible_page_at_center(), 1);
        // Noting the visible page must not reset the scroll offset (continuous mode).
        let scroll = display.scroll();
        display.note_visible_page(1);
        assert_eq!(display.current_page(), 1);
        assert_eq!(display.scroll(), scroll);
    }

    #[test]
    fn actual_size_resets_a_manual_zoom() {
        use crate::geometry::DisplayMode;

        let mut display = DisplayState::new();
        display.set_page_sizes(vec![(210.0, 297.0)]);
        display.set_viewport((400.0, 300.0), 1.0);
        display.set_mode(DisplayMode::FitWidth);
        assert!(
            display.zoom() < 0.7,
            "fit width should shrink an A4 page into 400 px: {}",
            display.zoom()
        );
        display.set_zoom(2.5);
        assert_eq!(display.mode(), DisplayMode::Custom);
        // Selecting 1:1 after zooming must reset the factor (it used to keep the manual zoom).
        display.set_mode(DisplayMode::ActualSize);
        assert_eq!(display.mode(), DisplayMode::ActualSize);
        assert_eq!(display.zoom(), 1.0);
    }
}
