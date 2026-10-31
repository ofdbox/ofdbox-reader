//! canvas2d presenter (shared by web and desktop webview).
//!
//! The display core splits a frame into tiles plus overlays; this presenter uploads
//! each tile with `putImageData` (dirty rects) and blends overlays with `fillRect`.
//! The interface stays the same if a wgpu canvas presenter replaces it later.

use wasm_bindgen::JsCast;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

use crate::frame::dirty_intersection;
use crate::present::{PresentError, Presenter, RenderedFrame};

/// Presenter based on a `<canvas>` 2D context.
pub struct Canvas2dPresenter {
    canvas: HtmlCanvasElement,
    ctx: CanvasRenderingContext2d,
    viewport_px: (u32, u32),
    dpr: f32,
}

impl Canvas2dPresenter {
    /// Create from an already mounted canvas.
    pub fn new(canvas: HtmlCanvasElement) -> Result<Self, PresentError> {
        let context = canvas
            .get_context("2d")
            .map_err(|error| {
                PresentError::Platform(format!("failed to get the 2d context: {error:?}"))
            })?
            .ok_or_else(|| PresentError::Platform("canvas has no 2d context".to_owned()))?;
        let ctx = context
            .dyn_into::<CanvasRenderingContext2d>()
            .map_err(|_| {
                PresentError::Platform(
                    "canvas context is not a CanvasRenderingContext2d".to_owned(),
                )
            })?;
        Ok(Self {
            canvas,
            ctx,
            viewport_px: (1, 1),
            dpr: 1.0,
        })
    }

    /// Canvas element (the UI sets its CSS size).
    pub fn canvas(&self) -> &HtmlCanvasElement {
        &self.canvas
    }

    fn put_tile(
        &self,
        placement: &crate::tiles::TilePlacement,
        tile: &crate::raster::TileImage,
        dirty: Option<(f64, f64, f64, f64)>,
    ) -> Result<(), PresentError> {
        let array = js_sys::Uint8ClampedArray::from(&tile.data[..]);
        let image = ImageData::new_with_js_u8_clamped_array_and_sh(&array, tile.width, tile.height)
            .map_err(|error| {
                PresentError::Platform(format!("failed to create ImageData: {error:?}"))
            })?;
        let (dirty_x, dirty_y, dirty_width, dirty_height) =
            dirty.unwrap_or((0.0, 0.0, f64::from(tile.width), f64::from(tile.height)));
        self.ctx
            .put_image_data_with_dirty_x_and_dirty_y_and_dirty_width_and_dirty_height(
                &image,
                f64::from(placement.x),
                f64::from(placement.y),
                dirty_x,
                dirty_y,
                dirty_width,
                dirty_height,
            )
            .map_err(|error| PresentError::Platform(format!("putImageData failed: {error:?}")))
    }
}

impl Presenter for Canvas2dPresenter {
    fn resize(&mut self, viewport_px: (u32, u32), dpr: f32) {
        self.viewport_px = viewport_px;
        self.dpr = dpr;
        self.canvas.set_width(viewport_px.0);
        self.canvas.set_height(viewport_px.1);
        // The UI sets the CSS size to match the layout; only the physical size is set here.
        let _ = &self.dpr;
    }

    fn present(&mut self, frame: &RenderedFrame) -> Result<(), PresentError> {
        let dirty = frame.plan.dirty.clone();
        for (placement, tile) in &frame.tiles {
            if placement.width == 0 || placement.height == 0 {
                continue;
            }
            let visible = dirty_intersection(placement, &dirty);
            let Some((dirty_x, dirty_y, dirty_width, dirty_height)) = visible else {
                continue;
            };
            self.put_tile(
                placement,
                tile,
                Some((dirty_x, dirty_y, dirty_width, dirty_height)),
            )?;
        }

        for overlay in &frame.plan.overlays {
            let color = format!(
                "rgba({},{},{},{})",
                overlay.color[0],
                overlay.color[1],
                overlay.color[2],
                f32::from(overlay.color[3]) / 255.0
            );
            self.ctx.set_fill_style_str(&color);
            self.ctx.fill_rect(
                f64::from(overlay.x),
                f64::from(overlay.y),
                f64::from(overlay.width),
                f64::from(overlay.height),
            );
        }
        Ok(())
    }
}
