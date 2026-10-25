//! canvas2d Presenter（Web / 桌面 webview 共用）。
//!
//! 显示核心把一帧拆成 tile + overlay，这里逐块 `putImageData`（带脏矩形），
//! overlay 用 `fillRect` 叠加；等将来 WebGPU 可用时可换成 wgpu canvas Presenter，
//! 接口保持不变。

use wasm_bindgen::JsCast;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

use crate::frame::dirty_intersection;
use crate::present::{PresentError, Presenter, RenderedFrame};

/// 基于 `<canvas>` 2D 上下文的 Presenter。
pub struct Canvas2dPresenter {
    canvas: HtmlCanvasElement,
    ctx: CanvasRenderingContext2d,
    viewport_px: (u32, u32),
    dpr: f32,
}

impl Canvas2dPresenter {
    /// 从已经挂载的 canvas 创建。
    pub fn new(canvas: HtmlCanvasElement) -> Result<Self, PresentError> {
        let context = canvas
            .get_context("2d")
            .map_err(|error| PresentError::Platform(format!("获取 2d 上下文失败: {error:?}")))?
            .ok_or_else(|| PresentError::Platform("canvas 没有 2d 上下文".to_owned()))?;
        let ctx = context
            .dyn_into::<CanvasRenderingContext2d>()
            .map_err(|_| PresentError::Platform("canvas 上下文不是 CanvasRenderingContext2d".to_owned()))?;
        Ok(Self {
            canvas,
            ctx,
            viewport_px: (1, 1),
            dpr: 1.0,
        })
    }

    /// canvas 元素（供 UI 设置 CSS 尺寸）。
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
            .map_err(|error| PresentError::Platform(format!("创建 ImageData 失败: {error:?}")))?;
        let (dirty_x, dirty_y, dirty_width, dirty_height) = dirty.unwrap_or((
            0.0,
            0.0,
            f64::from(tile.width),
            f64::from(tile.height),
        ));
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
            .map_err(|error| PresentError::Platform(format!("putImageData 失败: {error:?}")))
    }
}

impl Presenter for Canvas2dPresenter {
    fn resize(&mut self, viewport_px: (u32, u32), dpr: f32) {
        self.viewport_px = viewport_px;
        self.dpr = dpr;
        self.canvas.set_width(viewport_px.0);
        self.canvas.set_height(viewport_px.1);
        // CSS 尺寸由 UI 设置（保持与布局一致）；这里只设置物理像素。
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
