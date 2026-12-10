//! Rasterization: draw page content as RGBA bitmaps per tile region.
//!
//! [`Rasterizer`] lets vello_cpu, wgpu and future native backends be swapped;
//! the display core only depends on the trait, not on a specific GPU/CPU backend.

#[cfg(all(feature = "wgpu27", feature = "wgpu30"))]
compile_error!("enable only one of the `wgpu27` and `wgpu30` features");

#[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
pub mod wgpu;

use std::sync::Arc;

use ofdbox_folio::ir::{Page, Scene, Size};
use ofdbox_folio::render::{
    CacheBudget, CpuRenderer, PixelRect, RasterTarget, RenderOptions, RenderRegion,
};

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

    /// Copy a sub-rectangle into a new image.
    pub fn crop(&self, rect: PixelRect) -> Option<Self> {
        if rect.is_empty() || rect.right() > self.width || rect.bottom() > self.height {
            return None;
        }
        let width = rect.width;
        let height = rect.height;
        let stride = self.width as usize * 4;
        let row_bytes = width as usize * 4;
        let mut data = Vec::with_capacity(row_bytes * height as usize);
        for row in 0..height as usize {
            let start = (rect.y as usize + row) * stride + rect.x as usize * 4;
            data.extend_from_slice(&self.data[start..start + row_bytes]);
        }
        Some(Self {
            width,
            height,
            data,
        })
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

    /// Rasterize a region of a (possibly compacted) scene.
    fn rasterize_scene(&mut self, scene: &Scene, view: &TileView)
    -> Result<TileImage, RasterError>;

    /// Rasterize a union rectangle of a scene in one traversal, for later cropping.
    ///
    /// The default implementation renders the rectangle as one region; backends can
    /// override it with a faster union path.
    fn rasterize_union(
        &mut self,
        scene: &Scene,
        dpi: f64,
        rect: PixelRect,
    ) -> Result<TileImage, RasterError> {
        let view = TileView {
            key: TileKey::new(0, dpi.round().max(1.0) as u32, 0, 0),
            size_px: (rect.width, rect.height),
            origin_px: (f64::from(rect.x), f64::from(rect.y)),
            dpi,
        };
        self.rasterize_scene(scene, &view)
    }

    /// Drop the caches this backend keeps for decoded images and glyphs.
    ///
    /// They are keyed by document-local identities, so a new document must not reuse them.
    fn reset(&mut self) {}

    /// Backend kind.
    fn backend(&self) -> BackendKind;
}

/// vello_cpu backend.
pub struct CpuRasterizer {
    renderer: CpuRenderer,
    /// Shared budget the renderer was built with, so a reset keeps the same accounting.
    budget: Option<CacheBudget>,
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
            budget: None,
            last_diagnostics: 0,
        }
    }

    /// Create a rasterizer whose decoded-image cache shares `budget` with other
    /// renderers.
    pub fn with_shared_budget(budget: CacheBudget) -> Self {
        Self {
            renderer: CpuRenderer::with_shared_budget(RenderOptions::default(), budget.clone()),
            budget: Some(budget),
            last_diagnostics: 0,
        }
    }

    /// Drop the decoded-image and glyph caches kept by the renderer.
    pub fn reset(&mut self) {
        self.renderer = match &self.budget {
            Some(budget) => {
                CpuRenderer::with_shared_budget(RenderOptions::default(), budget.clone())
            }
            None => CpuRenderer::new(RenderOptions::default()),
        };
        self.last_diagnostics = 0;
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

    /// Render a scene region into a tile.
    pub fn rasterize_scene(
        &mut self,
        scene: &Scene,
        view: &TileView,
    ) -> Result<TileImage, RasterError> {
        let mut target = RasterTarget::from_pixels(view.size_px.0, view.size_px.1, view.dpi)?;
        self.renderer.render_scene_region(
            scene,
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

    /// Render a whole scene page.
    pub fn rasterize_scene_page(
        &mut self,
        scene: &Scene,
        dpi: f64,
    ) -> Result<TileImage, RasterError> {
        let mut target = RasterTarget::from_size(scene.size, dpi)?;
        self.renderer.render_scene(scene, &mut target)?;
        self.last_diagnostics = self.renderer.take_report().diagnostics.len();
        Ok(TileImage {
            width: u32::from(target.width()),
            height: u32::from(target.height()),
            data: target.into_data(),
        })
    }

    /// Render a scene thumbnail (longer side within `max_dimension`).
    pub fn rasterize_scene_thumbnail(
        &mut self,
        scene: &Scene,
        max_dimension: u32,
    ) -> Result<TileImage, RasterError> {
        let max_mm = scene.size.width.max(scene.size.height);
        let dpi = if max_mm > 0.0 {
            (f64::from(max_dimension.clamp(16, 4096)) * 25.4 / max_mm).clamp(1.0, 600.0)
        } else {
            30.0
        };
        self.rasterize_scene_page(scene, dpi)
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

    fn rasterize_scene(
        &mut self,
        scene: &Scene,
        view: &TileView,
    ) -> Result<TileImage, RasterError> {
        let mut target = RasterTarget::from_pixels(view.size_px.0, view.size_px.1, view.dpi)?;
        self.renderer.render_scene_region(
            scene,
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

    fn rasterize_union(
        &mut self,
        scene: &Scene,
        dpi: f64,
        rect: PixelRect,
    ) -> Result<TileImage, RasterError> {
        let target = self.renderer.render_union(scene, dpi, rect)?;
        self.last_diagnostics = self.renderer.take_report().diagnostics.len();
        Ok(TileImage {
            width: u32::from(target.width()),
            height: u32::from(target.height()),
            data: target.into_data(),
        })
    }

    fn reset(&mut self) {
        CpuRasterizer::reset(self);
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

    #[test]
    fn compacted_scenes_render_identically() {
        use std::sync::Arc;

        use ofdbox_folio::ir::{
            CompactLevel, CompactOptions, Element, FillRule, Group, Matrix, Paint, Path,
            PathElement, Point, Rgba, Scene, Size,
        };

        fn square(x: f64, y: f64, size: f64) -> Element {
            let mut path = Path::new();
            path.move_to(Point::new(x, y));
            path.line_to(Point::new(x + size, y));
            path.line_to(Point::new(x + size, y + size));
            path.line_to(Point::new(x, y + size));
            path.close();
            Element::Path(PathElement {
                path: Arc::new(path),
                transform: Matrix::IDENTITY,
                fill: Some(Paint::Color(Rgba::from_rgb(200, 30, 30))),
                stroke: None,
                rule: FillRule::NonZero,
            })
        }

        let mut scene = Scene {
            size: Size::new(40.0, 40.0),
            root: Group::default(),
            diagnostics: Vec::new(),
        };
        // One wrapper group per object, the way PDF-to-OFD converters emit scenes.
        for (x, y) in [(4.0, 4.0), (20.0, 4.0), (4.0, 20.0)] {
            let mut group = Group::default();
            group.children.push(square(x, y, 12.0));
            scene.root.children.push(Element::Group(group));
        }

        let view = TileView {
            key: TileKey::new(0, 96, 0, 0),
            size_px: (64, 64),
            origin_px: (0.0, 0.0),
            dpi: 96.0,
        };
        let mut cpu = CpuRasterizer::new();
        let original = cpu.rasterize_scene(&scene, &view).expect("original");
        for level in [CompactLevel::Safe, CompactLevel::Balanced] {
            let (compacted, stats) = scene.compact_with(&CompactOptions::for_level(level));
            assert!(
                stats.after < stats.before,
                "level {level:?} did not compact"
            );
            let image = cpu.rasterize_scene(&compacted, &view).expect("compacted");
            assert_eq!(original.data, image.data, "level {level:?} changed pixels");
        }
    }

    #[test]
    fn union_crop_matches_region_rendering() {
        use std::sync::Arc;

        use ofdbox_folio::ir::{
            Element, FillRule, Group, Matrix, Paint, Path, PathElement, Point, Rgba, Scene, Size,
        };

        fn square(x: f64, y: f64, size: f64, rgb: (u8, u8, u8)) -> Element {
            let mut path = Path::new();
            path.move_to(Point::new(x, y));
            path.line_to(Point::new(x + size, y));
            path.line_to(Point::new(x + size, y + size));
            path.line_to(Point::new(x, y + size));
            path.close();
            Element::Path(PathElement {
                path: Arc::new(path),
                transform: Matrix::IDENTITY,
                fill: Some(Paint::Color(Rgba::from_rgb(rgb.0, rgb.1, rgb.2))),
                stroke: None,
                rule: FillRule::NonZero,
            })
        }

        let scene = Scene {
            size: Size::new(40.0, 40.0),
            root: Group {
                children: vec![
                    square(2.0, 2.0, 10.0, (20, 40, 200)),
                    square(20.0, 18.0, 12.0, (200, 40, 20)),
                ],
                ..Group::default()
            },
            diagnostics: Vec::new(),
        };

        let dpi = 96.0_f64;
        let mut cpu = CpuRasterizer::new();
        let union = cpu
            .rasterize_union(&scene, dpi, PixelRect::new(0, 0, 128, 128))
            .expect("union");
        for (col, row) in [(0_u32, 0_u32), (1, 0), (0, 1), (1, 1)] {
            let view = TileView {
                key: TileKey::new(0, 96, col, row),
                size_px: (64, 64),
                origin_px: (f64::from(col) * 64.0, f64::from(row) * 64.0),
                dpi,
            };
            let single = cpu.rasterize_scene(&scene, &view).expect("single");
            let crop = union
                .crop(PixelRect::new(col * 64, row * 64, 64, 64))
                .expect("crop");
            assert_eq!(single.data, crop.data, "tile {col},{row} differs");
        }
    }

    #[test]
    fn rasterizers_share_the_decoded_image_budget() {
        use std::sync::Arc;

        use ofdbox_folio::ir::{
            Element, Group, ImageAsset, ImageElement, ImageFormat, Matrix, Rect, Scene, Size,
        };

        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, 8, 8);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("png header");
            writer
                .write_image_data(&[200, 30, 30, 255].repeat(64))
                .expect("png data");
        }
        let image = Arc::new(ImageAsset::new(ImageFormat::Png, Arc::from(png), 8, 8));
        let scene = Scene {
            size: Size::new(20.0, 20.0),
            root: Group {
                children: vec![Element::Image(ImageElement {
                    image,
                    rect: Rect::new(0.0, 0.0, 8.0, 8.0),
                    transform: Matrix::scale(1.0 / 8.0, 1.0 / 8.0),
                    alpha: 1.0,
                })],
                ..Group::default()
            },
            diagnostics: Vec::new(),
        };
        let view = TileView {
            key: TileKey::new(0, 96, 0, 0),
            size_px: (64, 64),
            origin_px: (0.0, 0.0),
            dpi: 96.0,
        };

        let budget = CacheBudget::new(1 << 20);
        let mut first = CpuRasterizer::with_shared_budget(budget.clone());
        first.rasterize_scene(&scene, &view).expect("first");
        let one_image = budget.used();
        assert!(one_image > 0, "the decoded image is charged to the budget");

        let mut second = CpuRasterizer::with_shared_budget(budget.clone());
        second.rasterize_scene(&scene, &view).expect("second");
        assert_eq!(
            budget.used(),
            one_image * 2,
            "both rasterizers charge their decoded images to one budget"
        );

        drop(first);
        assert_eq!(
            budget.used(),
            one_image,
            "dropping a rasterizer releases its share"
        );
    }
}
