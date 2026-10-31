//! 帧计划：一帧要画哪些 tile、overlay，以及需要刷新的脏区。

use crate::layout::DocumentLayout;
use crate::tiles::{TileKey, TilePlacement};

/// 脏区（视口设备像素坐标，可能为负）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirtyRect {
    /// 左上角 x。
    pub x: i32,
    /// 左上角 y。
    pub y: i32,
    /// 宽。
    pub width: u32,
    /// 高。
    pub height: u32,
}

impl DirtyRect {
    /// 创建脏区；宽或高为 0 时返回 `None`。
    pub fn new(x: i32, y: i32, width: u32, height: u32) -> Option<Self> {
        (width > 0 && height > 0).then_some(Self {
            x,
            y,
            width,
            height,
        })
    }

    /// 与视口求交；完全不可见时返回 `None`。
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

    /// 两块脏区是否有交集。
    pub fn intersects(self, other: Self) -> bool {
        self.x < other.x.saturating_add(other.width as i32)
            && other.x < self.x.saturating_add(self.width as i32)
            && self.y < other.y.saturating_add(other.height as i32)
            && other.y < self.y.saturating_add(self.height as i32)
    }

    /// 合并成更大的外接矩形。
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

/// 合并脏区：相互重叠的矩形合成外接矩形，最多迭代到稳定。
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

/// overlay 类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayKind {
    /// 搜索命中高亮。
    SearchHighlight,
    /// 文本选择。
    Selection,
}

/// 视口设备像素坐标下的 overlay 矩形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayRect {
    /// x。
    pub x: f64,
    /// y。
    pub y: f64,
    /// 宽。
    pub width: f64,
    /// 高。
    pub height: f64,
    /// 颜色（直通 RGBA）。
    pub color: [u8; 4],
    /// 类型。
    pub kind: OverlayKind,
}

impl OverlayRect {
    /// 转成整数脏区。
    pub fn dirty(self) -> Option<DirtyRect> {
        DirtyRect::new(
            self.x.floor() as i32 - 1,
            self.y.floor() as i32 - 1,
            self.width.ceil().max(1.0) as u32 + 2,
            self.height.ceil().max(1.0) as u32 + 2,
        )
    }
}

/// 搜索/选择高亮在页面坐标系（毫米）中的矩形。
#[derive(Clone, Debug, PartialEq)]
pub struct PageOverlay {
    /// 页索引。
    pub page: usize,
    /// 页内矩形（毫米）。
    pub rects: Vec<ofdbox_folio::ir::Rect>,
    /// 类型。
    pub kind: OverlayKind,
}

/// 一帧的绘制计划。
#[derive(Clone, Debug)]
pub struct FramePlan {
    /// 视口尺寸（设备像素）。
    pub viewport_px: (u32, u32),
    /// 设备像素比。
    pub dpr: f32,
    /// 缩放倍率。
    pub zoom: f64,
    /// 本帧渲染 DPI。
    pub dpi: f64,
    /// 文档布局。
    pub layout: DocumentLayout,
    /// 需要保证已光栅化的 tile。
    pub tiles: Vec<TileKey>,
    /// tile 在视口中的位置。
    pub placements: Vec<TilePlacement>,
    /// search/selection overlay。
    pub overlays: Vec<OverlayRect>,
    /// 需要刷新的脏区。
    pub dirty: Vec<DirtyRect>,
    /// 文档/字体等内容代数，用于 tile URL 失效。
    pub generation: u64,
}

impl FramePlan {
    /// 某个 tile 的放置位置。
    pub fn placement(&self, key: TileKey) -> Option<&TilePlacement> {
        self.placements
            .iter()
            .find(|placement| placement.key == key)
    }
}

/// 计算 tile 与脏区的交集，返回 tile 局部坐标 `(x, y, width, height)`。
///
/// Presenter 用它在 `putImageData` 时只更新真正变化的像素。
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
