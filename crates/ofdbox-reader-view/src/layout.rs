//! Document layout: places pages on a vertical "document coordinate" axis.
//!
//! Single-page mode only has the current page (top aligned, horizontally centered);
//! continuous mode stacks all pages with a gap. Coordinates are CSS px (no device pixel ratio).

use crate::geometry::page_display_size;

/// Gap between two pages in continuous mode (CSS px).
pub const PAGE_GAP_PX: f64 = 16.0;

/// Horizontal margin around the whole document (document coordinates, CSS px).
///
/// It behaves like the page gap: the page can be scrolled away from the edges, so the canvas shows
/// a margin beside the page while the page fills the viewport in the middle of a scroll (the
/// behaviour of WPS/Acrobat readers).
pub const CONTENT_PAD_X_PX: f64 = 32.0;

/// Vertical margin above and below the whole document (document coordinates, CSS px).
///
/// Smaller than the horizontal margin so the reading column feels dense while the left/right
/// gutter stays comfortable.
pub const CONTENT_PAD_Y_PX: f64 = 16.0;

/// Position of one page in document coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageSlot {
    /// Page index, 0-based.
    pub page: usize,
    /// Left edge in CSS px (centered within the viewport width).
    pub left_px: f64,
    /// Top edge in CSS px (document coordinates).
    pub top_px: f64,
    /// Display size in CSS px.
    pub size_px: (f64, f64),
}

impl PageSlot {
    /// Right edge.
    pub fn right_px(&self) -> f64 {
        self.left_px + self.size_px.0
    }

    /// Bottom edge.
    pub fn bottom_px(&self) -> f64 {
        self.top_px + self.size_px.1
    }

    /// Intersection with the viewport (document coordinates); `None` when disjoint.
    pub fn visible_local(
        &self,
        scroll: (f64, f64),
        viewport: (f64, f64),
    ) -> Option<(f64, f64, f64, f64)> {
        let x0 = (scroll.0 - self.left_px).max(0.0);
        let y0 = (scroll.1 - self.top_px).max(0.0);
        let x1 = (scroll.0 + viewport.0 - self.left_px).min(self.size_px.0);
        let y1 = (scroll.1 + viewport.1 - self.top_px).min(self.size_px.1);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some((x0, y0, x1, y1))
    }
}

/// Result of a document layout.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentLayout {
    /// Pages in the layout (single-page mode has only the current page).
    pub slots: Vec<PageSlot>,
    /// Total document height in CSS px.
    pub total_height_px: f64,
    /// Widest page width in CSS px, used for the horizontal scroll range.
    pub max_width_px: f64,
    /// Current zoom factor.
    pub zoom: f64,
}

impl DocumentLayout {
    /// Single page: lay out the current page, its top aligned with the viewport top.
    pub fn single(
        page_sizes: &[(f64, f64)],
        current: usize,
        zoom: f64,
        viewport: (f64, f64),
    ) -> Self {
        let page = page_sizes.get(current).copied().unwrap_or((210.0, 297.0));
        let size_px = page_display_size(zoom, page);
        let pad_x = CONTENT_PAD_X_PX;
        let pad_y = CONTENT_PAD_Y_PX;
        let left = pad_x + ((viewport.0 - 2.0 * pad_x - size_px.0) / 2.0).max(0.0);
        let slot = PageSlot {
            page: current,
            left_px: left,
            top_px: pad_y,
            size_px,
        };
        Self {
            slots: vec![slot],
            total_height_px: size_px.1 + 2.0 * pad_y,
            max_width_px: size_px.0 + 2.0 * pad_x,
            zoom,
        }
    }

    /// Continuous scrolling: stack all pages with a gap.
    pub fn continuous(
        page_sizes: &[(f64, f64)],
        zoom: f64,
        gap: f64,
        viewport: (f64, f64),
    ) -> Self {
        let pad_x = CONTENT_PAD_X_PX;
        let pad_y = CONTENT_PAD_Y_PX;
        let mut slots = Vec::with_capacity(page_sizes.len());
        let mut top = pad_y;
        let mut max_width = 0.0_f64;
        for (index, page) in page_sizes.iter().copied().enumerate() {
            let size_px = page_display_size(zoom, page);
            let left = pad_x + ((viewport.0 - 2.0 * pad_x - size_px.0) / 2.0).max(0.0);
            slots.push(PageSlot {
                page: index,
                left_px: left,
                top_px: top,
                size_px,
            });
            max_width = max_width.max(size_px.0);
            top += size_px.1 + gap;
        }
        let total_height = if slots.is_empty() {
            0.0
        } else {
            ((top - gap) + pad_y).max(0.0)
        };
        Self {
            slots,
            total_height_px: total_height,
            max_width_px: max_width + 2.0 * pad_x,
            zoom,
        }
    }

    /// Valid scroll offset range: `(max_x, max_y)`.
    pub fn max_scroll(&self, viewport: (f64, f64)) -> (f64, f64) {
        (
            (self.max_width_px - viewport.0).max(0.0),
            (self.total_height_px - viewport.1).max(0.0),
        )
    }

    /// Clamp a scroll offset into the valid range.
    pub fn clamp_scroll(&self, scroll: (f64, f64), viewport: (f64, f64)) -> (f64, f64) {
        let (max_x, max_y) = self.max_scroll(viewport);
        (
            if scroll.0.is_finite() {
                scroll.0.clamp(0.0, max_x)
            } else {
                0.0
            },
            if scroll.1.is_finite() {
                scroll.1.clamp(0.0, max_y)
            } else {
                0.0
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes() -> Vec<(f64, f64)> {
        vec![(210.0, 297.0), (210.0, 148.5)]
    }

    #[test]
    fn single_layout_centers_current_page() {
        let layout = DocumentLayout::single(&sizes(), 1, 1.0, (1000.0, 800.0));
        assert_eq!(layout.slots.len(), 1);
        let slot = layout.slots[0];
        assert_eq!(slot.page, 1);
        assert!(slot.left_px > 0.0);
        assert!((slot.left_px + slot.size_px.0 / 2.0 - 500.0).abs() < 0.51);
    }

    #[test]
    fn continuous_layout_stacks_with_gap() {
        let layout = DocumentLayout::continuous(&sizes(), 1.0, PAGE_GAP_PX, (800.0, 600.0));
        assert_eq!(layout.slots.len(), 2);
        assert_eq!(layout.slots[0].top_px, CONTENT_PAD_Y_PX);
        assert!(
            (layout.slots[1].top_px
                - (layout.slots[0].top_px + layout.slots[0].size_px.1 + PAGE_GAP_PX))
                .abs()
                < 0.01
        );
        assert!(layout.total_height_px > layout.slots[1].top_px);
    }

    #[test]
    fn visible_local_clips_to_viewport() {
        let layout = DocumentLayout::continuous(&sizes(), 1.0, 0.0, (800.0, 600.0));
        let slot = layout.slots[1];
        // The viewport sits fully inside the middle of the second page.
        let scroll = (0.0, slot.top_px + 100.0);
        let visible = slot.visible_local(scroll, (800.0, 200.0)).expect("visible");
        assert!((visible.1 - 100.0).abs() < 0.01);
    }

    #[test]
    fn clamp_scroll_limits_to_content() {
        let layout = DocumentLayout::single(&sizes(), 0, 1.0, (800.0, 600.0));
        let scroll = layout.clamp_scroll((-10.0, 1e9), (800.0, 600.0));
        assert_eq!(scroll.0, 0.0);
        assert!((scroll.1 - (layout.total_height_px - 600.0)).abs() < 0.01);
    }
}
