//! OFDBox Reader 的显示核心。
//!
//! 设计目标：把「文档内容怎么显示」从 UI 框架里抽出来，外部 UI 只负责：
//! 1. 给一块可绘制区域（视口 CSS 尺寸 + 设备像素比）；
//! 2. 设置缩放/显示模式/滚动/当前页/搜索高亮；
//! 3. 把 [`ViewCore::plan`] 给出的 tile 和脏区交给平台 Presenter 上屏。
//!
//! 核心自身不依赖任何 UI 框架，也不碰 DOM/JS/wgpu 设备：
//! - Web / 桌面 webview：`present::canvas2d` 逐块 `putImageData`，或用
//!   `TileSource` 走 `ofdbox://` 自定义协议提供 PNG；
//! - 未来 native：Presenter 把 tile 纹理交给 dioxus-native / gpui 自绘。
//!
//! 光栅后端通过 [`Rasterizer`] 抽象，目前提供 vello_cpu（[`CpuRasterizer`]）；
//! wgpu 后端在自己的 crate/feature 里实现同一 trait，即可与 CPU 后端互换。

pub mod cache;
pub mod compose;
pub mod core;
pub mod frame;
pub mod geometry;
pub mod layout;
pub mod present;
pub mod raster;
pub mod tiles;

pub use cache::{DEFAULT_TILE_BUDGET_BYTES, TileCache};
pub use compose::{FrameImage, PAPER, compose_frame, compose_png, encode_png};
pub use core::{ViewCore, ViewError, ViewParams, overlay_from_rects, search_hit_positions};
pub use frame::{
    DirtyRect, FramePlan, OverlayKind, OverlayRect, PageOverlay, merge_dirty,
};
pub use geometry::{
    DisplayMode, PX_PER_MM, actual_size, clamp_zoom, dpi_bucket, dpi_for_zoom,
    page_device_size, page_display_size, zoom_for_mode,
};
pub use layout::{DocumentLayout, PAGE_GAP_PX, PageSlot};
pub use present::{
    DEFAULT_TILE_BASE, PresentError, Presenter, RenderedFrame, TileSource, TileSourceError,
    WebviewTile, parse_tile_uri, tile_uri, tile_uri_at, webview_tiles,
};
pub use raster::{
    BackendKind, CpuRasterizer, RasterError, Rasterizer, TileImage, TileView,
    rasterize_page_tiles, tile_views_for_page,
};
pub use tiles::{TILE_PX, TileKey, TilePlacement, tile_range, tile_size};

#[cfg(all(target_arch = "wasm32", feature = "canvas"))]
pub use present::canvas2d::Canvas2dPresenter;
