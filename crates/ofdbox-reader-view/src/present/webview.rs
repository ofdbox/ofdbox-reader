//! Transitional webview presenter: turns a [`FramePlan`] into a list
//! of `<img>` elements the webview can consume (desktop `ofdbox://` custom protocol).
//!
//! While the page area still uses `<img>` instead of a canvas, the UI only needs to:
//! ```ignore
//! for tile in webview_tiles(&plan) {
//!     rsx! { img { src: "{tile.url}", style: "left:{tile.x}px;top:{tile.y}px;width:{tile.width}px;height:{tile.height}px;" } }
//! }
//! ```
//! Switching to native / canvas later only means handing the same plan to another presenter.

use crate::frame::FramePlan;
use crate::present::tile_uri;

/// One tile the webview has to load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebviewTile {
    /// `ofdbox://tile/...` URL (desktop custom protocol or web server).
    pub url: String,
    /// Viewport x in device pixels.
    pub x: i32,
    /// Viewport y in device pixels.
    pub y: i32,
    /// Width in device pixels.
    pub width: u32,
    /// Height in device pixels.
    pub height: u32,
}

/// Turn the visible tiles of a frame plan into webview `<img>` entries.
pub fn webview_tiles(plan: &FramePlan) -> Vec<WebviewTile> {
    plan.placements
        .iter()
        .filter(|placement| placement.visible(plan.viewport_px))
        .map(|placement| WebviewTile {
            url: tile_uri(&placement.key, plan.generation),
            x: placement.x,
            y: placement.y,
            width: placement.width,
            height: placement.height,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{DirtyRect, OverlayKind, OverlayRect};
    use crate::layout::DocumentLayout;
    use crate::tiles::{TileKey, TilePlacement};

    fn plan() -> FramePlan {
        let key = TileKey::new(3, 192, 1, 2);
        FramePlan {
            viewport_px: (1280, 900),
            dpr: 2.0,
            zoom: 2.0,
            dpi: 192.0,
            layout: DocumentLayout {
                slots: Vec::new(),
                total_height_px: 0.0,
                max_width_px: 0.0,
                zoom: 2.0,
            },
            tiles: vec![key],
            placements: vec![TilePlacement {
                key,
                x: -20,
                y: 40,
                width: 512,
                height: 512,
            }],
            overlays: vec![OverlayRect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
                color: [255, 0, 0, 128],
                kind: OverlayKind::SearchHighlight,
            }],
            dirty: vec![DirtyRect::new(0, 0, 10, 10).expect("dirty")],
            generation: 7,
        }
    }

    #[test]
    fn webview_tiles_carry_protocol_url_and_position() {
        let tiles = webview_tiles(&plan());
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].url, "ofdbox://tile/3/192/1/2.png?g=7");
        assert_eq!((tiles[0].x, tiles[0].y), (-20, 40));
        assert_eq!((tiles[0].width, tiles[0].height), (512, 512));
    }

    #[test]
    fn offscreen_tiles_are_filtered() {
        let mut plan = plan();
        plan.placements[0].x = 2000;
        assert!(webview_tiles(&plan).is_empty());
    }
}
