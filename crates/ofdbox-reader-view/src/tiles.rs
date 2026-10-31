//! Tile grid and keys.
//!
//! The display core cuts a page into fixed device-pixel tiles (512x512 by default);
//! the cache key is (page, DPI bucket, column, row). Zooming only changes the DPI bucket,
//! scrolling only produces new columns/rows, so old tiles stay reusable.

/// Default tile edge length in device pixels.
pub const TILE_PX: u32 = 512;

/// Tile cache key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileKey {
    /// Page index.
    pub page: u32,
    /// DPI bucket (integer DPI).
    pub dpi: u32,
    /// Column.
    pub col: u32,
    /// Row.
    pub row: u32,
}

impl TileKey {
    /// Create a key.
    pub fn new(page: usize, dpi: u32, col: u32, row: u32) -> Self {
        Self {
            page: page as u32,
            dpi,
            col,
            row,
        }
    }
}

/// Placement of a tile in the viewport (device pixels).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TilePlacement {
    /// Cache key.
    pub key: TileKey,
    /// Left edge x in viewport device pixels (may be negative).
    pub x: i32,
    /// Top edge y.
    pub y: i32,
    /// Draw width (edge tiles are smaller than 512).
    pub width: u32,
    /// Draw height.
    pub height: u32,
}

impl TilePlacement {
    /// Right edge (exclusive).
    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.width as i32)
    }

    /// Bottom edge (exclusive).
    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.height as i32)
    }

    /// Whether it intersects the viewport.
    pub fn visible(&self, viewport: (u32, u32)) -> bool {
        self.x < viewport.0 as i32
            && self.y < viewport.1 as i32
            && self.right() > 0
            && self.bottom() > 0
    }
}

/// Compute the tile column/row range a page needs to cover at the given device size.
///
/// Returns `(col0, col1, row0, row1)`, inclusive.
pub fn tile_range(
    page_device_size: (u32, u32),
    visible_px: (u32, u32, u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    let (x0, y0, x1, y1) = visible_px;
    if x1 <= x0 || y1 <= y0 || page_device_size.0 == 0 || page_device_size.1 == 0 {
        return None;
    }
    let col0 = x0 / TILE_PX;
    let col1 = (x1.saturating_sub(1)) / TILE_PX;
    let row0 = y0 / TILE_PX;
    let row1 = (y1.saturating_sub(1)) / TILE_PX;
    Some((
        col0.min(page_device_size.0.saturating_sub(1) / TILE_PX),
        col1.min(page_device_size.0.saturating_sub(1) / TILE_PX),
        row0.min(page_device_size.1.saturating_sub(1) / TILE_PX),
        row1.min(page_device_size.1.saturating_sub(1) / TILE_PX),
    ))
}

/// Size of one tile in whole-page device pixel coordinates.
pub fn tile_size(page_device_size: (u32, u32), col: u32, row: u32) -> (u32, u32) {
    let width = TILE_PX
        .min(page_device_size.0.saturating_sub(col * TILE_PX))
        .max(1);
    let height = TILE_PX
        .min(page_device_size.1.saturating_sub(row * TILE_PX))
        .max(1);
    (width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_range_covers_visible_rect() {
        let page = (1200, 800);
        let range = tile_range(page, (500, 100, 1200, 700)).expect("range");
        assert_eq!(range, (0, 2, 0, 1));
    }

    #[test]
    fn tile_size_clamps_at_page_edge() {
        let page = (600, 1100);
        assert_eq!(tile_size(page, 0, 0), (512, 512));
        assert_eq!(tile_size(page, 1, 2), (88, 76));
    }

    #[test]
    fn empty_rect_has_no_tiles() {
        assert!(tile_range((100, 100), (10, 10, 10, 20)).is_none());
    }

    #[test]
    fn placement_visibility() {
        let key = TileKey::new(0, 96, 0, 0);
        let placement = TilePlacement {
            key,
            x: -100,
            y: 10,
            width: 512,
            height: 512,
        };
        assert!(placement.visible((1280, 800)));
        let outside = TilePlacement {
            x: 2000,
            y: 0,
            ..placement
        };
        assert!(!outside.visible((1280, 800)));
    }
}
