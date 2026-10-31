//! tile 网格与键。
//!
//! 显示核心把页面切成固定设备像素大小的 tile（默认 512×512），
//! 缓存键 = (页, DPI 桶, 列, 行)。缩放变化只让 DPI 桶变化，滚动只会
//! 产生新的行列，因此旧 tile 可以继续复用。

/// 默认 tile 边长（设备像素）。
pub const TILE_PX: u32 = 512;

/// tile 缓存键。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileKey {
    /// 页索引。
    pub page: u32,
    /// DPI 桶（整数 DPI）。
    pub dpi: u32,
    /// 列。
    pub col: u32,
    /// 行。
    pub row: u32,
}

impl TileKey {
    /// 创建键。
    pub fn new(page: usize, dpi: u32, col: u32, row: u32) -> Self {
        Self {
            page: page as u32,
            dpi,
            col,
            row,
        }
    }
}

/// tile 在视口中的放置位置（设备像素）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TilePlacement {
    /// 缓存键。
    pub key: TileKey,
    /// 左上角 x（视口设备像素，可为负）。
    pub x: i32,
    /// 左上角 y。
    pub y: i32,
    /// 绘制宽度（页边 tile 会小于 512）。
    pub width: u32,
    /// 绘制高度。
    pub height: u32,
}

impl TilePlacement {
    /// 右边界（不含）。
    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.width as i32)
    }

    /// 下边界（不含）。
    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.height as i32)
    }

    /// 与视口是否相交。
    pub fn visible(&self, viewport: (u32, u32)) -> bool {
        self.x < viewport.0 as i32
            && self.y < viewport.1 as i32
            && self.right() > 0
            && self.bottom() > 0
    }
}

/// 生成一页在设备像素下需要覆盖的 tile 行列范围。
///
/// 返回 `(col0, col1, row0, row1)`，范围为闭区间。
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

/// 单块 tile 在整页设备像素坐标中的尺寸。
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
