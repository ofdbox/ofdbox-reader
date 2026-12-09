//! Headless composition: combines a frame plan and the tile cache into one RGBA image.
//!
//! Used by headless tests, CLI export and the desktop bitmap protocol; the canvas2d
//! presenter follows the same drawing rules, just uploading tile by tile.

use crate::cache::TileCache;
use crate::frame::{FramePlan, OverlayRect};
use crate::raster::TileImage;

/// One composed frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameImage {
    /// Width in device pixels.
    pub width: u32,
    /// Height in device pixels.
    pub height: u32,
    /// Raw RGBA8 data.
    pub data: Vec<u8>,
}

impl FrameImage {
    /// Read a pixel.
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

/// Compose the background (white, the paper color).
pub const PAPER: [u8; 4] = [255, 255, 255, 255];

/// Compose a frame into a full image; missing tiles keep the background.
pub fn compose_frame(plan: &FramePlan, cache: &mut TileCache) -> FrameImage {
    let (width, height) = plan.viewport_px;
    let mut data = vec![0u8; (width as usize) * (height as usize) * 4];
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&PAPER);
    }

    for placement in &plan.placements {
        let Some(tile) = cache.get(placement.key) else {
            continue;
        };
        let x = placement.x.max(0);
        let y = placement.y.max(0);
        let skip_x = (x - placement.x) as u32;
        let skip_y = (y - placement.y) as u32;
        let copy_width = placement
            .width
            .saturating_sub(skip_x)
            .min(width.saturating_sub(x as u32));
        let copy_height = placement
            .height
            .saturating_sub(skip_y)
            .min(height.saturating_sub(y as u32));
        if copy_width == 0 || copy_height == 0 {
            continue;
        }
        let src_stride = tile.width as usize * 4;
        let dst_stride = width as usize * 4;
        for row in 0..copy_height {
            let src_start = ((skip_y + row) as usize) * src_stride + skip_x as usize * 4;
            let dst_start = ((y as u32 + row) as usize) * dst_stride + x as usize * 4;
            let len = copy_width as usize * 4;
            if let (Some(src), Some(dst)) = (
                tile.data.get(src_start..src_start + len),
                data.get_mut(dst_start..dst_start + len),
            ) {
                dst.copy_from_slice(src);
            }
        }
    }

    for overlay in &plan.overlays {
        blend_overlay(&mut data, width, height, *overlay);
    }

    FrameImage {
        width,
        height,
        data,
    }
}

fn blend_overlay(data: &mut [u8], width: u32, height: u32, overlay: OverlayRect) {
    let x0 = overlay.x.floor().max(0.0) as u32;
    let y0 = overlay.y.floor().max(0.0) as u32;
    let x1 = (overlay.x + overlay.width).ceil().min(f64::from(width)) as u32;
    let y1 = (overlay.y + overlay.height).ceil().min(f64::from(height)) as u32;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let alpha = f32::from(overlay.color[3]) / 255.0;
    for y in y0..y1 {
        for x in x0..x1 {
            let index = ((y * width + x) * 4) as usize;
            let Some(pixel) = data.get_mut(index..index + 4) else {
                continue;
            };
            for channel in 0..3 {
                let src = f32::from(overlay.color[channel]);
                let dst = f32::from(pixel[channel]);
                pixel[channel] = (src * alpha + dst * (1.0 - alpha)).round() as u8;
            }
        }
    }
}

/// Compose and encode as PNG.
pub fn compose_png(plan: &FramePlan, cache: &mut TileCache) -> Result<Vec<u8>, png::EncodingError> {
    let image = compose_frame(plan, cache);
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&image.data)?;
    }
    Ok(out)
}

/// Encode one tile as PNG (for protocol images).
pub fn encode_png(tile: &TileImage) -> Result<Vec<u8>, png::EncodingError> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, tile.width, tile.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&tile.data)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::frame::{DirtyRect, FramePlan};
    use crate::geometry::DisplayMode;
    use crate::layout::DocumentLayout;
    use crate::tiles::{TileKey, TilePlacement};

    fn plan_with_tile() -> (FramePlan, TileCache) {
        let key = TileKey::new(0, 96, 0, 0);
        let layout = DocumentLayout {
            slots: Vec::new(),
            total_height_px: 0.0,
            max_width_px: 0.0,
            zoom: 1.0,
        };
        let plan = FramePlan {
            viewport_px: (64, 64),
            dpr: 1.0,
            zoom: 1.0,
            dpi: 96.0,
            layout,
            tiles: vec![key],
            placements: vec![TilePlacement {
                key,
                x: 0,
                y: 0,
                width: 64,
                height: 64,
            }],
            overlays: Vec::new(),
            dirty: vec![DirtyRect::new(0, 0, 64, 64).expect("dirty")],
            generation: 0,
        };
        let mut cache = TileCache::new(1 << 20);
        cache.insert(
            key,
            Arc::new(TileImage {
                width: 64,
                height: 64,
                data: [255, 0, 0, 255].repeat(64 * 64),
            }),
        );
        (plan, cache)
    }

    #[test]
    fn composes_tile_into_frame() {
        let (plan, mut cache) = plan_with_tile();
        let frame = compose_frame(&plan, &mut cache);
        assert_eq!(frame.pixel(10, 10), Some([255, 0, 0, 255]));
        assert_eq!(frame.width, 64);
    }

    #[test]
    fn missing_tiles_leave_paper_background() {
        let (plan, _) = plan_with_tile();
        let mut empty = TileCache::new(1 << 20);
        let frame = compose_frame(&plan, &mut empty);
        assert_eq!(frame.pixel(10, 10), Some(PAPER));
    }

    #[test]
    fn overlays_blend_over_content() {
        let (mut plan, mut cache) = plan_with_tile();
        plan.overlays.push(OverlayRect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 16.0,
            color: [0, 0, 255, 128],
            kind: crate::frame::OverlayKind::SearchHighlight,
        });
        let frame = compose_frame(&plan, &mut cache);
        let pixel = frame.pixel(2, 2).expect("pixel");
        assert!(
            pixel[2] > 100,
            "blue channel should be raised by the overlay: {pixel:?}"
        );
        assert!(
            pixel[0] < 200,
            "red channel should be blended in: {pixel:?}"
        );
    }

    #[test]
    fn display_mode_round_trip_keeps_default() {
        assert_eq!(DisplayMode::default(), DisplayMode::Custom);
    }
}
