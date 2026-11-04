//! Local layout and tile planning, mirroring `ViewCore::plan` on the UI thread.
//!
//! The document itself lives on the background worker thread (`ViewCore` is not `Send`),
//! so the UI keeps a plain-data copy of the view parameters and computes layout and tile
//! placements locally. That keeps scrolling/zooming off the worker round-trip path.

use ofdbox_reader_view::{
    DisplayMode, DocumentLayout, PAGE_GAP_PX, TILE_PX, TileKey, TilePlacement, clamp_zoom,
    dpi_bucket, page_device_size, tile_range, tile_size, zoom_for_mode,
};

/// View parameters mirrored from the document session.
#[derive(Clone, Debug)]
pub struct ViewParams {
    pub page_sizes: Vec<(f64, f64)>,
    pub current: usize,
    pub zoom: f64,
    pub mode: DisplayMode,
    pub continuous: bool,
    pub scroll: (f64, f64),
    pub viewport_css: (f64, f64),
    pub dpr: f32,
}

impl ViewParams {
    /// Zoom after applying the display mode (fit modes compute it from the viewport).
    pub fn effective_zoom(&self) -> f64 {
        if self.mode.is_fit() {
            clamp_zoom(zoom_for_mode(
                self.mode,
                self.viewport_css,
                &self.page_sizes,
                self.current,
                self.zoom,
            ))
        } else {
            clamp_zoom(self.zoom)
        }
    }

    fn device_scale(&self) -> f64 {
        if self.dpr.is_finite() && self.dpr > 0.0 {
            f64::from(self.dpr)
        } else {
            1.0
        }
    }
}

/// Layout plus the visible tile placements for one frame.
pub struct Plan {
    pub layout: DocumentLayout,
    pub viewport_px: (u32, u32),
    pub dpi: u32,
    pub placements: Vec<TilePlacement>,
}

/// Compute layout and tile placements for the current view parameters.
pub fn plan(params: &ViewParams) -> Option<Plan> {
    if params.page_sizes.is_empty() {
        return None;
    }

    let zoom = params.effective_zoom();
    let layout = if params.continuous {
        DocumentLayout::continuous(&params.page_sizes, zoom, PAGE_GAP_PX, params.viewport_css)
    } else {
        DocumentLayout::single(
            &params.page_sizes,
            params.current,
            zoom,
            params.viewport_css,
        )
    };
    let scroll = layout.clamp_scroll(params.scroll, params.viewport_css);
    let device = params.device_scale();
    let viewport_px = (
        (params.viewport_css.0 * device).max(1.0) as u32,
        (params.viewport_css.1 * device).max(1.0) as u32,
    );
    let bucket = dpi_bucket(96.0 * zoom * device);

    let mut placements = Vec::new();
    for slot in &layout.slots {
        let Some((vx0, vy0, vx1, vy1)) = slot.visible_local(scroll, params.viewport_css) else {
            continue;
        };
        let page_mm = params
            .page_sizes
            .get(slot.page)
            .copied()
            .unwrap_or((210.0, 297.0));
        let page_device = page_device_size(page_mm, f64::from(bucket));

        let origin_x = ((slot.left_px - scroll.0) * device).round();
        let origin_y = ((slot.top_px - scroll.1) * device).round();
        let px0 = (vx0 * device).floor().max(0.0) as u32;
        let py0 = (vy0 * device).floor().max(0.0) as u32;
        let px1 = ((vx1 * device).ceil().max(0.0) as u32).min(page_device.0);
        let py1 = ((vy1 * device).ceil().max(0.0) as u32).min(page_device.1);

        let Some((col0, col1, row0, row1)) = tile_range(page_device, (px0, py0, px1, py1)) else {
            continue;
        };
        for row in row0..=row1 {
            for col in col0..=col1 {
                let size = tile_size(page_device, col, row);
                let placement = TilePlacement {
                    key: TileKey::new(slot.page, bucket, col, row),
                    x: (origin_x + f64::from(col * TILE_PX)).round() as i32,
                    y: (origin_y + f64::from(row * TILE_PX)).round() as i32,
                    width: size.0,
                    height: size.1,
                };
                if placement.visible(viewport_px) {
                    placements.push(placement);
                }
            }
        }
    }

    Some(Plan {
        layout,
        viewport_px,
        dpi: bucket,
        placements,
    })
}

/// Page index whose slot contains the viewport center (for status/thumbnails).
pub fn current_page(
    layout: &DocumentLayout,
    scroll: (f64, f64),
    viewport_css: (f64, f64),
) -> usize {
    let center_y = scroll.1 + viewport_css.1 * 0.5;
    for slot in &layout.slots {
        if center_y >= slot.top_px && center_y < slot.bottom_px() {
            return slot.page;
        }
    }
    layout.slots.first().map(|slot| slot.page).unwrap_or(0)
}
