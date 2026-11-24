//! Display core of OFDBox Reader.
//!
//! Goal: pull "how document content is displayed" out of the UI framework; the UI only:
//! 1. provides a drawable area (viewport CSS size plus device pixel ratio);
//! 2. sets zoom, display mode, scroll, current page and search highlights;
//! 3. hands the tiles and dirty rects from [`ViewCore::plan`] to a platform presenter.
//!
//! The core depends on no UI framework and touches no DOM/JS/wgpu device:
//! - `present::canvas2d` uploads tiles with `putImageData` (wasm only), and [`TileSource`]
//!   serves PNGs through a per-tile URL (the custom-protocol path of the former webviews);
//! - the iced desktop app samples tile textures that folio's wgpu backend rendered on iced's
//!   own device, so a native presenter needs no readback.
//!
//! Raster backends are abstracted by [`Rasterizer`]; vello_cpu ([`CpuRasterizer`]) is built in and
//! a wgpu backend implements the same trait behind its own feature/crate and is swappable.

pub mod cache;
pub mod compose;
pub mod core;
pub mod display;
pub mod frame;
pub mod geometry;
pub mod layout;
pub mod present;
#[cfg(all(feature = "render-service", target_arch = "wasm32"))]
compile_error!(
    "the `render-service` feature is not available on wasm32: it wraps folio's native render pipeline service"
);
#[cfg(all(feature = "render-service", not(target_arch = "wasm32")))]
pub mod pipeline;
#[cfg(all(feature = "render-service", not(target_arch = "wasm32")))]
mod plan_scheduler;
pub mod raster;
pub mod tiles;

/// Scene compaction preset used for render-only scene copies.
pub use ofdbox_folio::ir::CompactLevel;
pub use ofdbox_folio::ir::TextPosition;
/// Source format of an opened document.
pub use ofdbox_folio::ir::SourceFormat;
/// Format hints used when opening a document (Markdown needs an explicit format).
pub use ofdbox_reader_core::OpenHints;

pub use cache::{DEFAULT_TILE_BUDGET_BYTES, TileCache};
pub use compose::{FrameImage, PAPER, compose_frame, compose_png, encode_png};
pub use core::{ViewCore, ViewError, search_hit_positions};
pub use display::{DisplayState, ViewParams, overlay_from_rects};
pub use frame::{DirtyRect, FramePlan, OverlayKind, OverlayRect, PageOverlay, merge_dirty};
pub use geometry::{
    DisplayMode, PX_PER_MM, actual_size, clamp_zoom, dpi_bucket, dpi_for_zoom, page_device_size,
    page_display_size, zoom_for_mode,
};
pub use layout::{DocumentLayout, PAGE_GAP_PX, PageSlot};
pub use present::{
    DEFAULT_TILE_BASE, PresentError, Presenter, RenderedFrame, SelectionResult, TileSource,
    TileSourceError, WebviewTile, parse_tile_uri, tile_uri, tile_uri_at, webview_tiles,
};
pub use raster::{
    BackendKind, CpuRasterizer, RasterError, Rasterizer, TileImage, TileView, rasterize_page_tiles,
    tile_views_for_page,
};
pub use tiles::{TILE_PX, TileKey, TilePlacement, tile_range, tile_size};

pub use ofdbox_folio::render::CacheBudget;

/// Default limit for the decoded-image budget shared by reader renderers.
pub const DEFAULT_SHARED_IMAGE_BUDGET_BYTES: u64 = 256 * 1024 * 1024;

/// Returns the process-wide decoded-image budget shared by reader renderers.
///
/// The preview service, the tile pipeline and the CPU/GPU rasterizers can all
/// charge their decoded-image caches to this single budget, so a long paging
/// session stays within one decoded-image limit instead of one limit per
/// renderer.
static SHARED_IMAGE_BUDGET: std::sync::OnceLock<CacheBudget> = std::sync::OnceLock::new();

/// Initializes the process-wide decoded-image budget before any renderer is created.
///
/// The first call wins; later calls are ignored so renderers never see a budget change.
pub fn init_shared_image_budget(bytes: u64) {
    let _ = SHARED_IMAGE_BUDGET.set(CacheBudget::new(bytes.max(16 * 1024 * 1024)));
}

/// The process-wide decoded-image budget shared by preview, tile and thumbnail renderers.
pub fn shared_image_budget() -> CacheBudget {
    SHARED_IMAGE_BUDGET
        .get_or_init(|| CacheBudget::new(DEFAULT_SHARED_IMAGE_BUDGET_BYTES))
        .clone()
}

/// Asynchronous whole-page previews (folio render pipeline service, native only).
#[cfg(all(feature = "render-service", not(target_arch = "wasm32")))]
pub use pipeline::{
    PagePreviewService, PreviewError, PreviewEvent, PreviewFitRequest, PreviewPriority,
    PreviewRequest, TileRequest,
};

#[cfg(all(target_arch = "wasm32", feature = "canvas"))]
pub use present::canvas2d::Canvas2dPresenter;
