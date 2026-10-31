//! 视图几何：显示模式、缩放换算。
//!
//! 这里的数学与 UI 无关，Web / 桌面 webview / 将来的 native 共用同一套，
//! 保证三端缩放、贴合方式一致。

/// 1 毫米在 96 dpi 下的 CSS 像素数。
pub const PX_PER_MM: f64 = 96.0 / 25.4;

/// 自适应类模式预留的像素余量。
///
/// 页面正好等于可用区域时，浏览器/布局引擎的整数取整会顶出一条多余的滚动条，
/// 留 2px 余量避免「自适应高度却出现滚动条」。
pub const FIT_SLACK: f64 = 2.0;

/// 缩放倍率限制在 10%–800%。
pub fn clamp_zoom(zoom: f64) -> f64 {
    if zoom.is_finite() {
        zoom.clamp(0.1, 8.0)
    } else {
        1.0
    }
}

/// 显示模式：决定缩放倍率怎么算（倍率 1.0 = 实际大小）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DisplayMode {
    /// 实际大小：100%，1 毫米按 96 dpi 换算成 CSS 像素。
    ActualSize,
    /// 自适应宽度：按文档**最宽**的页铺满可用宽度。
    FitWidth,
    /// 自适应高度：按文档**最高**的页铺满可用高度。
    FitHeight,
    /// 自适应页面：按**当前页**整页可见（宽高取较小者）。
    FitPage,
    /// 手动缩放。
    #[default]
    Custom,
}

impl DisplayMode {
    /// 界面上的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::ActualSize => "实际大小",
            Self::FitWidth => "自适应宽度",
            Self::FitHeight => "自适应高度",
            Self::FitPage => "自适应页面",
            Self::Custom => "自定义",
        }
    }

    /// 是否是「自动算倍率」的模式。
    pub fn is_fit(self) -> bool {
        matches!(self, Self::FitWidth | Self::FitHeight | Self::FitPage)
    }
}

/// 页面在实际大小（100%）下的 CSS 像素尺寸。
pub fn actual_size(page_mm: (f64, f64)) -> (f64, f64) {
    (
        page_mm.0.max(0.1) * PX_PER_MM,
        page_mm.1.max(0.1) * PX_PER_MM,
    )
}

/// 计算某个显示模式对应的缩放倍率；`Custom` 时原样返回 `current_zoom`。
pub fn zoom_for_mode(
    mode: DisplayMode,
    stage: (f64, f64),
    pages: &[(f64, f64)],
    current: usize,
    current_zoom: f64,
) -> f64 {
    let (stage_width, stage_height) = (stage.0.max(1.0), stage.1.max(1.0));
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

/// 页面在屏幕上的显示尺寸（CSS px），向下取整到整像素。
pub fn page_display_size(zoom: f64, page_mm: (f64, f64)) -> (f64, f64) {
    let (width, height) = actual_size(page_mm);
    let zoom = clamp_zoom(zoom);
    (
        (width * zoom).floor().max(1.0),
        (height * zoom).floor().max(1.0),
    )
}

/// 当前缩放 + 设备像素比对应的渲染 DPI。
pub fn dpi_for_zoom(zoom: f64, dpr: f32) -> f64 {
    let zoom = clamp_zoom(zoom);
    let dpr = if dpr.is_finite() && dpr > 0.0 {
        f64::from(dpr)
    } else {
        1.0
    };
    96.0 * zoom * dpr
}

/// 页面在设备像素下的尺寸。
pub fn page_device_size(page_mm: (f64, f64), dpi: f64) -> (u32, u32) {
    let width = (page_mm.0.max(0.1) * dpi / 25.4).ceil().max(1.0);
    let height = (page_mm.1.max(0.1) * dpi / 25.4).ceil().max(1.0);
    (width as u32, height as u32)
}

/// DPI 量化成整数，作为 tile 缓存的键的一部分。
pub fn dpi_bucket(dpi: f64) -> u32 {
    dpi.round().clamp(1.0, 8192.0) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a4() -> (f64, f64) {
        (210.0, 297.0)
    }

    #[test]
    fn actual_size_uses_96_dpi() {
        let size = page_display_size(1.0, a4());
        assert_eq!(size.0, (210.0 * PX_PER_MM).floor(), "宽: {size:?}");
        assert_eq!(size.1, (297.0 * PX_PER_MM).floor(), "高: {size:?}");
        let raw = actual_size(a4());
        assert!((raw.0 - 793.7).abs() < 1.0, "A4 宽约 794px: {raw:?}");
    }

    #[test]
    fn fit_width_uses_the_widest_page() {
        let pages = [(210.0, 297.0), (420.0, 297.0)];
        let zoom = zoom_for_mode(DisplayMode::FitWidth, (800.0, 600.0), &pages, 0, 1.0);
        let first = page_display_size(zoom, pages[0]);
        let second = page_display_size(zoom, pages[1]);
        assert!((second.0 - 798.0).abs() < 1.0, "最宽页应铺满: {second:?}");
        assert!(
            (first.0 * 2.0 - second.0).abs() < 2.0,
            "窄页按同一倍率: {first:?}"
        );
    }

    #[test]
    fn fit_height_uses_the_tallest_page() {
        let pages = [(210.0, 297.0), (210.0, 594.0)];
        let zoom = zoom_for_mode(DisplayMode::FitHeight, (800.0, 600.0), &pages, 0, 1.0);
        let second = page_display_size(zoom, pages[1]);
        assert!((second.1 - 598.0).abs() < 1.0, "最高页应铺满: {second:?}");
    }

    #[test]
    fn fit_page_uses_the_current_page() {
        let pages = [(210.0, 297.0), (210.0, 594.0)];
        let first = zoom_for_mode(DisplayMode::FitPage, (800.0, 600.0), &pages, 0, 1.0);
        let second = zoom_for_mode(DisplayMode::FitPage, (800.0, 600.0), &pages, 1, 1.0);
        assert!(first > second, "长页的自适应页面倍率更小");
    }

    #[test]
    fn actual_size_mode_ignores_current_zoom() {
        let zoom = zoom_for_mode(DisplayMode::ActualSize, (400.0, 300.0), &[a4()], 0, 4.0);
        assert!((zoom - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn manual_zoom_is_clamped() {
        assert_eq!(clamp_zoom(1.0), 1.0);
        assert_eq!(clamp_zoom(0.01), 0.1);
        assert_eq!(clamp_zoom(9.0), 8.0);
        assert_eq!(clamp_zoom(f64::NAN), 1.0);
    }

    #[test]
    fn dpi_tracks_zoom_and_dpr() {
        assert!((dpi_for_zoom(1.0, 1.0) - 96.0).abs() < f64::EPSILON);
        assert!((dpi_for_zoom(2.0, 2.0) - 384.0).abs() < f64::EPSILON);
        assert_eq!(dpi_bucket(383.6), 384);
        assert_eq!(page_device_size(a4(), 96.0), (794, 1123));
    }
}
