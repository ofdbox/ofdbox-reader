//! Frame plan: which tiles and overlays to draw and which dirty regions to refresh.

use crate::layout::DocumentLayout;
use crate::tiles::{TileKey, TilePlacement};

/// Dirty rect in viewport device pixels (may be negative).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirtyRect {
    /// Left edge x.
    pub x: i32,
    /// Top edge y.
    pub y: i32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl DirtyRect {
    /// Create a dirty rect; returns `None` when width or height is zero.
    pub fn new(x: i32, y: i32, width: u32, height: u32) -> Option<Self> {
        (width > 0 && height > 0).then_some(Self {
            x,
            y,
            width,
            height,
        })
    }

    /// Intersect with the viewport; returns `None` when fully invisible.
    pub fn clamp_to(self, viewport: (u32, u32)) -> Option<Self> {
        let x0 = self.x.max(0);
        let y0 = self.y.max(0);
        let x1 = self
            .x
            .saturating_add(self.width as i32)
            .min(viewport.0 as i32);
        let y1 = self
            .y
            .saturating_add(self.height as i32)
            .min(viewport.1 as i32);
        Self::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
    }

    /// Whether two dirty rects intersect.
    pub fn intersects(self, other: Self) -> bool {
        self.x < other.x.saturating_add(other.width as i32)
            && other.x < self.x.saturating_add(self.width as i32)
            && self.y < other.y.saturating_add(other.height as i32)
            && other.y < self.y.saturating_add(self.height as i32)
    }

    /// Merge into a larger bounding rect.
    pub fn union(self, other: Self) -> Self {
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self
            .x
            .saturating_add(self.width as i32)
            .max(other.x.saturating_add(other.width as i32));
        let y1 = self
            .y
            .saturating_add(self.height as i32)
            .max(other.y.saturating_add(other.height as i32));
        Self {
            x: x0,
            y: y0,
            width: (x1 - x0).max(1) as u32,
            height: (y1 - y0).max(1) as u32,
        }
    }
}

/// Merge dirty rects: overlapping rects become their bounding rect, iterated to a stable set.
pub fn merge_dirty(mut rects: Vec<DirtyRect>, viewport: (u32, u32)) -> Vec<DirtyRect> {
    let mut merged: Vec<DirtyRect> = Vec::new();
    for rect in rects.drain(..) {
        let Some(rect) = rect.clamp_to(viewport) else {
            continue;
        };
        let mut rect = rect;
        let mut index = 0;
        while index < merged.len() {
            if merged[index].intersects(rect) {
                rect = merged.remove(index).union(rect);
                index = 0;
            } else {
                index += 1;
            }
        }
        merged.push(rect);
    }
    merged
}

/// Overlay kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayKind {
    /// Search hit highlight.
    SearchHighlight,
    /// Text selection.
    Selection,
}

/// Overlay rect in viewport device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayRect {
    /// x。
    pub x: f64,
    /// y。
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
    /// Color (straight RGBA).
    pub color: [u8; 4],
    /// Kind.
    pub kind: OverlayKind,
}

impl OverlayRect {
    /// Convert to an integer dirty rect.
    pub fn dirty(self) -> Option<DirtyRect> {
        DirtyRect::new(
            self.x.floor() as i32 - 1,
            self.y.floor() as i32 - 1,
            self.width.ceil().max(1.0) as u32 + 2,
            self.height.ceil().max(1.0) as u32 + 2,
        )
    }
}

/// Search/selection highlight rect in page coordinates (millimeters).
#[derive(Clone, Debug, PartialEq)]
pub struct PageOverlay {
    /// Page index.
    pub page: usize,
    /// Rect within the page (millimeters).
    pub rects: Vec<ofdbox_folio::ir::Rect>,
    /// Kind.
    pub kind: OverlayKind,
}

/// Draw plan of one frame.
#[derive(Clone, Debug)]
pub struct FramePlan {
    /// Viewport size in device pixels.
    pub viewport_px: (u32, u32),
    /// Device pixel ratio.
    pub dpr: f32,
    /// Zoom factor.
    pub zoom: f64,
    /// Render DPI of this frame.
    pub dpi: f64,
    /// Document layout.
    pub layout: DocumentLayout,
    /// Tiles that must be rasterized.
    pub tiles: Vec<TileKey>,
    /// Tile placements in the viewport.
    pub placements: Vec<TilePlacement>,
    /// search/selection overlay。
    pub overlays: Vec<OverlayRect>,
    /// Dirty rects to refresh.
    pub dirty: Vec<DirtyRect>,
    /// Content generation (document/fonts) used for tile URL invalidation.
    pub generation: u64,
}

impl FramePlan {
    /// Empty plan, used before the first layout (no document open yet).
    pub fn empty() -> Self {
        Self {
            viewport_px: (1, 1),
            dpr: 1.0,
            zoom: 1.0,
            dpi: 96.0,
            layout: DocumentLayout::single(&[], 0, 1.0, (1.0, 1.0)),
            tiles: Vec::new(),
            placements: Vec::new(),
            overlays: Vec::new(),
            dirty: Vec::new(),
            generation: 0,
        }
    }

    /// Placement of one tile.
    pub fn placement(&self, key: TileKey) -> Option<&TilePlacement> {
        self.placements
            .iter()
            .find(|placement| placement.key == key)
    }
}

/// Intersect a tile with dirty rects, returning tile-local `(x, y, width, height)`.
///
/// The presenter uses it to update only the changed pixels in `putImageData`.
pub fn dirty_intersection(
    placement: &TilePlacement,
    dirty: &[DirtyRect],
) -> Option<(f64, f64, f64, f64)> {
    let mut bounds: Option<(i32, i32, i32, i32)> = None;
    for rect in dirty {
        let x0 = rect.x.max(placement.x);
        let y0 = rect.y.max(placement.y);
        let x1 = rect
            .x
            .saturating_add(rect.width as i32)
            .min(placement.right());
        let y1 = rect
            .y
            .saturating_add(rect.height as i32)
            .min(placement.bottom());
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        bounds = Some(match bounds {
            None => (x0, y0, x1, y1),
            Some((bx0, by0, bx1, by1)) => (bx0.min(x0), by0.min(y0), bx1.max(x1), by1.max(y1)),
        });
    }
    bounds.map(|(x0, y0, x1, y1)| {
        (
            f64::from(x0 - placement.x),
            f64::from(y0 - placement.y),
            f64::from(x1 - x0),
            f64::from(y1 - y0),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: u32, h: u32) -> DirtyRect {
        DirtyRect::new(x, y, w, h).expect("rect")
    }

    #[test]
    fn dirty_rects_merge_when_overlapping() {
        let merged = merge_dirty(
            vec![
                rect(0, 0, 100, 100),
                rect(50, 50, 100, 100),
                rect(400, 0, 10, 10),
            ],
            (800, 800),
        );
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0], rect(0, 0, 150, 150));
    }

    #[test]
    fn dirty_rects_clip_to_viewport() {
        let merged = merge_dirty(vec![rect(-10, -10, 20, 20)], (100, 100));
        assert_eq!(merged, vec![rect(0, 0, 10, 10)]);
    }

    #[test]
    fn empty_or_outside_dirty_is_dropped() {
        assert!(merge_dirty(vec![rect(200, 0, 10, 10)], (100, 100)).is_empty());
        assert!(DirtyRect::new(0, 0, 0, 10).is_none());
    }

    #[test]
    fn overlay_dirty_is_inflated() {
        let overlay = OverlayRect {
            x: 10.2,
            y: 20.7,
            width: 30.1,
            height: 5.0,
            color: [255, 0, 0, 80],
            kind: OverlayKind::SearchHighlight,
        };
        let dirty = overlay.dirty().expect("dirty");
        assert_eq!((dirty.x, dirty.y), (9, 19));
        assert!(dirty.width >= 32);
    }
}
