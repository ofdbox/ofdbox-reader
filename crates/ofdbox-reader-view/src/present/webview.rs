//! webview 过渡 Presenter：把 [`FramePlan`] 变成 webview 可以直接消费的
//! `<img>` 列表（配合桌面 `ofdbox://` 自定义协议）。
//!
//! 页面区暂时不换 canvas 时，UI 只需：
//! ```ignore
//! for tile in webview_tiles(&plan) {
//!     rsx! { img { src: "{tile.url}", style: "left:{tile.x}px;top:{tile.y}px;width:{tile.width}px;height:{tile.height}px;" } }
//! }
//! ```
//! 之后切换 native / canvas 时，同一份 plan 改交给对应 Presenter 即可。

use crate::frame::FramePlan;
use crate::present::tile_uri;

/// 一块需要 webview 加载的 tile。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebviewTile {
    /// `ofdbox://tile/...` URL（指向桌面自定义协议或 web 端服务）。
    pub url: String,
    /// 视口设备像素 x。
    pub x: i32,
    /// 视口设备像素 y。
    pub y: i32,
    /// 宽（设备像素）。
    pub width: u32,
    /// 高（设备像素）。
    pub height: u32,
}

/// 把帧计划里的可见 tile 转成 webview `<img>` 列表。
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
