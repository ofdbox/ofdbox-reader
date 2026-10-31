//! Rasterization: draw page content as RGBA bitmaps per tile region.
//!
//! [`Rasterizer`] lets vello_cpu, wgpu and future native backends be swapped;
//! the display core only depends on the trait, not on a specific GPU/CPU backend.

#[cfg(feature = "wgpu")]
pub mod wgpu;

use std::sync::Arc;

use ofdbox_folio::ir::{Page, Size};
use ofdbox_folio::render::{CpuRenderer, RasterTarget, RenderOptions, RenderRegion};

use crate::geometry::{dpi_bucket, page_device_size};
use crate::tiles::{TILE_PX, TileKey};

/// RGBA8 bitmap of one tile (straight alpha).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Raw RGBA8 data, length = width x height x 4.
    pub data: Vec<u8>,
}

impl TileImage {
    /// Number of bytes used.
    pub fn bytes(&self) -> usize {
        self.data.len()
    }

    /// Top-left pixel (for tests).
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let index = ((y * self.width + x) * 4) as usize;
        self.data
            .get(index..index + 4)
            .map(|slice| [slice[0], slice[1], slice[2], slice[3]])
    }
}

/// Inputs for rasterizing one tile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileView {
    /// Cache key.
    pub key: TileKey,
    /// Pixel size of this tile (edge tiles are smaller than 512).
    pub size_px: (u32, u32),
    /// Top-left position of this tile in whole-page device pixel coordinates.
    pub origin_px: (f64, f64),
    /// Render DPI.
    pub dpi: f64,
}

/// Raster backend kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendKind {
    /// vello_cpu。
    Cpu,
    /// wgpu compute。
    Wgpu,
}

/// Rasterization error.
#[derive(Debug, thiserror::Error)]
pub enum RasterError {
    /// Renderer failure.
    #[error("rasterization failed: {0}")]
    Render(#[from] ofdbox_folio::render::RenderError),
    /// The backend does not support some elements (e.g. wgpu has no images yet).
    #[error("unsupported by backend: {0}")]
    Unsupported(String),
}

/// Swappable raster backend.
pub trait Rasterizer {
    /// Rasterize one tile.
    fn rasterize(&mut self, page: &Page, view: &TileView) -> Result<TileImage, RasterError>;

    /// Backend kind.
    fn backend(&self) -> BackendKind;
}

/// vello_cpu backend.
pub struct CpuRasterizer {
    renderer: CpuRenderer,
    /// Diagnostics from the last render (e.g. image decode failures), shown by the UI.
    last_diagnostics: usize,
}

impl Default for CpuRasterizer {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuRasterizer {
    /// Create with default options.
    pub fn new() -> Self {
        Self {
            renderer: CpuRenderer::new(RenderOptions::default()),
            last_diagnostics: 0,
        }
    }

    /// Diagnostics count of the last render.
    pub fn last_diagnostics(&self) -> usize {
        self.last_diagnostics
    }

    /// Render a full-page thumbnail (longer side within `max_dimension`).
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

    /// Render the full page (tests/export).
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

/// View parameters of all tiles of one page.
pub fn tile_views_for_page(page_index: usize, page_mm: (f64, f64), dpi: f64) -> Vec<TileView> {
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

/// Convenience: rasterize all tiles of a page with the given backend.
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
        // 794x1123 -> 2x3 tiles.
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
