//! Presentation layer: turns a frame plan plus tiles into platform draw calls.
//!
//! - [`canvas2d`]: wasm only, one `putImageData` per tile;
//! - [`TileSource`]: rasterize + cache + PNG per tile URL (the custom-protocol path);
//! - native presenters (the iced desktop app) sample tile textures directly instead.

pub mod tile_source;
pub mod webview;

#[cfg(all(target_arch = "wasm32", feature = "canvas"))]
pub mod canvas2d;

pub use tile_source::{
    DEFAULT_TILE_BASE, SelectionResult, TileSource, TileSourceError, parse_tile_uri, tile_uri,
    tile_uri_at,
};
pub use webview::{WebviewTile, webview_tiles};

use std::sync::Arc;

use crate::frame::{DirtyRect, FramePlan};
use crate::raster::TileImage;
use crate::tiles::TilePlacement;

/// A frame of already rasterized tiles.
pub struct RenderedFrame {
    /// Frame plan.
    pub plan: FramePlan,
    /// Tiles matching `plan.placements`, in the same order.
    pub tiles: Vec<(TilePlacement, Arc<TileImage>)>,
}

impl RenderedFrame {
    /// Look up a rasterized tile by key.
    pub fn tile(&self, key: crate::tiles::TileKey) -> Option<&Arc<TileImage>> {
        self.tiles
            .iter()
            .find(|(placement, _)| placement.key == key)
            .map(|(_, tile)| tile)
    }
}

/// Presentation error.
#[derive(Debug, thiserror::Error)]
pub enum PresentError {
    /// Platform draw failure.
    #[error("presentation failed: {0}")]
    Platform(String),
    /// PNG encoding failed.
    #[error("encoding failed: {0}")]
    Encode(#[from] png::EncodingError),
}

/// Platform presenter.
pub trait Presenter {
    /// Drawable area changed (device pixels).
    fn resize(&mut self, viewport_px: (u32, u32), dpr: f32);

    /// Present one frame.
    fn present(&mut self, frame: &RenderedFrame) -> Result<(), PresentError>;

    /// Dirty region of this frame (for debugging/tests; defaults to frame.plan.dirty).
    fn dirty(&self, frame: &RenderedFrame) -> Vec<DirtyRect> {
        frame.plan.dirty.clone()
    }
}
