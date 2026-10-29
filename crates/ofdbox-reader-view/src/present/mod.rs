//! 上屏层：把「帧计划 + tile」变成具体平台的绘制调用。
//!
//! - [`canvas2d`]：Web / 桌面 webview，逐块 `putImageData`；
//! - [`TileSource`]：桌面自定义协议（`ofdbox://`）按 URL 取 PNG；
//! - 将来的 native Presenter（dioxus-native/gpui）把 tile 纹理交给 UI 框架。

pub mod tile_source;
pub mod webview;

#[cfg(all(target_arch = "wasm32", feature = "canvas"))]
pub mod canvas2d;

pub use tile_source::{
    DEFAULT_TILE_BASE, TileSource, TileSourceError, parse_tile_uri, tile_uri, tile_uri_at,
};
pub use webview::{WebviewTile, webview_tiles};

use std::sync::Arc;

use crate::frame::{DirtyRect, FramePlan};
use crate::raster::TileImage;
use crate::tiles::TilePlacement;

/// 一帧已经光栅化好的 tile。
pub struct RenderedFrame {
    /// 帧计划。
    pub plan: FramePlan,
    /// 与 `plan.placements` 对应的 tile（顺序一致）。
    pub tiles: Vec<(TilePlacement, Arc<TileImage>)>,
}

impl RenderedFrame {
    /// 按 tile 键找已光栅化的图。
    pub fn tile(&self, key: crate::tiles::TileKey) -> Option<&Arc<TileImage>> {
        self.tiles
            .iter()
            .find(|(placement, _)| placement.key == key)
            .map(|(_, tile)| tile)
    }
}

/// 上屏错误。
#[derive(Debug, thiserror::Error)]
pub enum PresentError {
    /// 平台绘制失败。
    #[error("上屏失败: {0}")]
    Platform(String),
    /// PNG 编码失败。
    #[error("编码失败: {0}")]
    Encode(#[from] png::EncodingError),
}

/// 平台 Presenter。
pub trait Presenter {
    /// 绘制区域变化（设备像素）。
    fn resize(&mut self, viewport_px: (u32, u32), dpr: f32);

    /// 呈现一帧。
    fn present(&mut self, frame: &RenderedFrame) -> Result<(), PresentError>;

    /// 本帧脏区（供调试/测试，默认取 frame.plan.dirty）。
    fn dirty(&self, frame: &RenderedFrame) -> Vec<DirtyRect> {
        frame.plan.dirty.clone()
    }
}
