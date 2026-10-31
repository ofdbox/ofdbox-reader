//! 文档布局：把页面排到一条“文档坐标”的竖轴上。
//!
//! 单页模式只有当前页（顶部对齐、水平居中）；连续滚动模式把所有页按间距堆叠。
//! 坐标统一用 CSS px（未乘设备像素比），tile 计划再换算成设备像素。

use crate::geometry::page_display_size;

/// 连续滚动时两页之间的间距（CSS px）。
pub const PAGE_GAP_PX: f64 = 16.0;

/// 一页在文档坐标中的位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageSlot {
    /// 页索引（从 0 开始）。
    pub page: usize,
    /// 左边界（CSS px，已按视口宽度居中）。
    pub left_px: f64,
    /// 上边界（CSS px，文档坐标）。
    pub top_px: f64,
    /// 显示尺寸（CSS px）。
    pub size_px: (f64, f64),
}

impl PageSlot {
    /// 右边界。
    pub fn right_px(&self) -> f64 {
        self.left_px + self.size_px.0
    }

    /// 下边界。
    pub fn bottom_px(&self) -> f64 {
        self.top_px + self.size_px.1
    }

    /// 与视口（文档坐标）相交的部分；不相交返回 `None`。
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

/// 文档布局结果。
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentLayout {
    /// 参与布局的页面（单页模式只有当前页）。
    pub slots: Vec<PageSlot>,
    /// 文档总高度（CSS px）。
    pub total_height_px: f64,
    /// 最宽的页面宽度（CSS px），用于横向滚动范围。
    pub max_width_px: f64,
    /// 当前缩放倍率。
    pub zoom: f64,
}

impl DocumentLayout {
    /// 单页：只布局当前页，页面顶部与视口顶部对齐。
    pub fn single(
        page_sizes: &[(f64, f64)],
        current: usize,
        zoom: f64,
        viewport: (f64, f64),
    ) -> Self {
        let page = page_sizes.get(current).copied().unwrap_or((210.0, 297.0));
        let size_px = page_display_size(zoom, page);
        let left = ((viewport.0 - size_px.0) / 2.0).max(0.0);
        let slot = PageSlot {
            page: current,
            left_px: left,
            top_px: 0.0,
            size_px,
        };
        Self {
            slots: vec![slot],
            total_height_px: size_px.1,
            max_width_px: size_px.0,
            zoom,
        }
    }

    /// 连续滚动：所有页面按间距堆叠。
    pub fn continuous(
        page_sizes: &[(f64, f64)],
        zoom: f64,
        gap: f64,
        viewport: (f64, f64),
    ) -> Self {
        let mut slots = Vec::with_capacity(page_sizes.len());
        let mut top = 0.0;
        let mut max_width = 0.0_f64;
        for (index, page) in page_sizes.iter().copied().enumerate() {
            let size_px = page_display_size(zoom, page);
            let left = ((viewport.0 - size_px.0) / 2.0).max(0.0);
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
            (top - gap).max(0.0)
        };
        Self {
            slots,
            total_height_px: total_height,
            max_width_px: max_width,
            zoom,
        }
    }

    /// 滚动偏移的合法范围：`(max_x, max_y)`。
    pub fn max_scroll(&self, viewport: (f64, f64)) -> (f64, f64) {
        (
            (self.max_width_px - viewport.0).max(0.0),
            (self.total_height_px - viewport.1).max(0.0),
        )
    }

    /// 滚动偏移钳制到合法范围。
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
        assert_eq!(layout.slots[0].top_px, 0.0);
        assert!((layout.slots[1].top_px - (layout.slots[0].size_px.1 + PAGE_GAP_PX)).abs() < 0.01);
        assert!(layout.total_height_px > layout.slots[1].top_px);
    }

    #[test]
    fn visible_local_clips_to_viewport() {
        let layout = DocumentLayout::continuous(&sizes(), 1.0, 0.0, (800.0, 600.0));
        let slot = layout.slots[1];
        // 视口完全落进第二页的中部。
        let scroll = (0.0, slot.top_px + 100.0);
        let visible = slot.visible_local(scroll, (800.0, 200.0)).expect("可见");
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
