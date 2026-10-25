//! 光栅化：把页面内容按 tile 区域画成 RGBA 位图。
//!
//! 抽象出 [`Rasterizer`] 是为了让 vello_cpu / wgpu / 未来 native 后端可以互换；
//! 显示核心只依赖这个 trait，不关心具体 GPU/CPU 实现。

#[cfg(feature = "wgpu")]
pub mod wgpu;

use std::sync::Arc;

use ofdbox_folio::ir::{Page, Size};
use ofdbox_folio::render::{CpuRenderer, RasterTarget, RenderRegion, RenderOptions};

use crate::geometry::{dpi_bucket, page_device_size};
use crate::tiles::{TileKey, TILE_PX};

/// 一张 tile 的 RGBA8 位图（直通 alpha）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileImage {
    /// 宽（像素）。
    pub width: u32,
    /// 高（像素）。
    pub height: u32,
    /// 直通 RGBA8 数据，长度 = width × height × 4。
    pub data: Vec<u8>,
}

impl TileImage {
    /// 占用字节数。
    pub fn bytes(&self) -> usize {
        self.data.len()
    }

    /// 左上角像素（用于测试）。
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let index = ((y * self.width + x) * 4) as usize;
        self.data.get(index..index + 4).map(|slice| {
            [slice[0], slice[1], slice[2], slice[3]]
        })
    }
}

/// 一次 tile 光栅的入参。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileView {
    /// 缓存键。
    pub key: TileKey,
    /// 本块 tile 的像素尺寸（页边会小于 512）。
    pub size_px: (u32, u32),
    /// 本块左上角在整页设备像素坐标中的位置。
    pub origin_px: (f64, f64),
    /// 渲染 DPI。
    pub dpi: f64,
}

/// 光栅后端类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendKind {
    /// vello_cpu。
    Cpu,
    /// wgpu compute。
    Wgpu,
}

/// 光栅错误。
#[derive(Debug, thiserror::Error)]
pub enum RasterError {
    /// 渲染器报错。
    #[error("光栅化失败: {0}")]
    Render(#[from] ofdbox_folio::render::RenderError),
    /// 该后端不支持页面里的某些元素（例如 wgpu 暂不支持图片）。
    #[error("后端不支持: {0}")]
    Unsupported(String),
}

/// 可替换的光栅后端。
pub trait Rasterizer {
    /// 光栅化一块 tile。
    fn rasterize(&mut self, page: &Page, view: &TileView) -> Result<TileImage, RasterError>;

    /// 后端类型。
    fn backend(&self) -> BackendKind;
}

/// vello_cpu 后端。
pub struct CpuRasterizer {
    renderer: CpuRenderer,
    /// 最近一次渲染产生的诊断条数（例如图片解码失败），供 UI 展示。
    last_diagnostics: usize,
}

impl Default for CpuRasterizer {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuRasterizer {
    /// 使用默认选项创建。
    pub fn new() -> Self {
        Self {
            renderer: CpuRenderer::new(RenderOptions::default()),
            last_diagnostics: 0,
        }
    }

    /// 最近一次渲染的诊断条数。
    pub fn last_diagnostics(&self) -> usize {
        self.last_diagnostics
    }

    /// 渲染整页缩略图（长边不超过 `max_dimension`）。
    pub fn rasterize_thumbnail(
        &mut self,
        page: &Page,
        max_dimension: u32,
    ) -> Result<TileImage, RasterError> {
        let size = page.display_size();
        let max_mm = size.width.max(size.height);
        let dpi = if max_mm > 0.0 {
            (f64::from(max_dimension.clamp(16, 4096)) * 25.4 / max_mm).clamp(1.0, 600.0)
        } else {
            30.0
        };
        let mut target = RasterTarget::from_size(size, dpi)?;
        self.renderer.render_scene(&page.content, &mut target)?;
        self.last_diagnostics = self.renderer.take_report().diagnostics.len();
        Ok(TileImage {
            width: u32::from(target.width()),
            height: u32::from(target.height()),
            data: target.into_data(),
        })
    }

    /// 渲染整页（测试/导出用）。
    pub fn rasterize_page(&mut self, page: &Page, dpi: f64) -> Result<TileImage, RasterError> {
        let size: Size = page.display_size();
        let mut target = RasterTarget::from_size(size, dpi)?;
        self.renderer.render_scene(&page.content, &mut target)?;
        self.last_diagnostics = self.renderer.take_report().diagnostics.len();
        Ok(TileImage {
            width: u32::from(target.width()),
            height: u32::from(target.height()),
            data: target.into_data(),
        })
    }
}

impl Rasterizer for CpuRasterizer {
    fn rasterize(&mut self, page: &Page, view: &TileView) -> Result<TileImage, RasterError> {
        let mut target = RasterTarget::from_pixels(view.size_px.0, view.size_px.1, view.dpi)?;
        self.renderer.render_scene_region(
            &page.content,
            &mut target,
            RenderRegion::new(view.origin_px, view.dpi),
        )?;
        self.last_diagnostics = self.renderer.take_report().diagnostics.len();
        Ok(TileImage {
            width: u32::from(target.width()),
            height: u32::from(target.height()),
            data: target.into_data(),
        })
    }

    fn backend(&self) -> BackendKind {
        BackendKind::Cpu
    }
}

/// 为一页计算所有 tile 的视图参数。
pub fn tile_views_for_page(
    page_index: usize,
    page_mm: (f64, f64),
    dpi: f64,
) -> Vec<TileView> {
    let device = page_device_size(page_mm, dpi);
    let cols = device.0.div_ceil(TILE_PX);
    let rows = device.1.div_ceil(TILE_PX);
    let bucket = dpi_bucket(dpi);
    let mut views = Vec::with_capacity((cols * rows) as usize);
    for row in 0..rows {
        for col in 0..cols {
            let size = crate::tiles::tile_size(device, col, row);
            views.push(TileView {
                key: TileKey::new(page_index, bucket, col, row),
                size_px: size,
                origin_px: (
                    f64::from(col) * f64::from(TILE_PX),
                    f64::from(row) * f64::from(TILE_PX),
                ),
                dpi,
            });
        }
    }
    views
}

/// 便捷函数：用指定后端渲染一页的所有 tile。
pub fn rasterize_page_tiles(
    rasterizer: &mut dyn Rasterizer,
    page_index: usize,
    page: &Arc<Page>,
    page_mm: (f64, f64),
    dpi: f64,
) -> Result<Vec<(TileKey, TileImage)>, RasterError> {
    let mut out = Vec::new();
    for view in tile_views_for_page(page_index, page_mm, dpi) {
        out.push((view.key, rasterizer.rasterize(page, &view)?));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_views_cover_page() {
        let views = tile_views_for_page(0, (210.0, 297.0), 96.0);
        // 794×1123 → 2×3 块。
        assert_eq!(views.len(), 6);
        assert_eq!(views[0].size_px, (512, 512));
        assert_eq!(views[1].origin_px, (512.0, 0.0));
    }

    #[test]
    fn tile_image_pixel_access() {
        let image = TileImage {
            width: 2,
            height: 2,
            data: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
        };
        assert_eq!(image.pixel(1, 0), Some([5, 6, 7, 8]));
        assert_eq!(image.pixel(2, 0), None);
    }
}
