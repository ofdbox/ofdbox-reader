//! 按 URL 提供 tile 的显示核心封装。
//!
//! 桌面端把 [`TileSource`] 放进 `Arc<Mutex<_>>`，在 wry 自定义协议回调里
//! `ofdbox://tile/{page}/{dpi}/{col}/{row}.png?g={generation}` 取 PNG；
//! Web 端也可以把它当“按需光栅化 + 缓存”的入口。

use std::sync::Arc;

use crate::cache::{DEFAULT_TILE_BUDGET_BYTES, TileCache};
use crate::compose::encode_png;
use crate::core::{ViewCore, ViewError};
use crate::frame::{DirtyRect, merge_dirty};
use crate::present::RenderedFrame;
use crate::raster::{CpuRasterizer, RasterError, Rasterizer, TileImage};
use crate::tiles::TileKey;

/// tile 服务错误。
#[derive(Debug, thiserror::Error)]
pub enum TileSourceError {
    /// 视图/文档错误。
    #[error(transparent)]
    View(#[from] ViewError),
    /// 光栅化错误。
    #[error(transparent)]
    Raster(#[from] RasterError),
    /// PNG 编码错误。
    #[error("PNG 编码失败: {0}")]
    Encode(#[from] png::EncodingError),
}

/// 同时驻留的页面内容上限。
///
/// 图片型文档（扫描件、报纸）单页解码结果可达几十 MB，而一屏通常只看 1~2 页；
/// 超过这个数量就释放已解析的页面，避免边翻边把整本都留在内存里。
const MAX_RESIDENT_PAGES: usize = 3;

/// 显示核心 + 光栅后端 + tile 缓存。
pub struct TileSource {
    core: ViewCore,
    rasterizer: Box<dyn Rasterizer>,
    /// CPU 缩略图后端（缩略图固定走 CPU，不占 GPU 资源）。
    cpu_thumbnail: CpuRasterizer,
    cache: TileCache,
    /// 最近请求过的页（用于限制驻留的页面内容）。
    recent_pages: Vec<u32>,
}

impl Default for TileSource {
    fn default() -> Self {
        Self::new(DEFAULT_TILE_BUDGET_BYTES)
    }
}

impl TileSource {
    /// 创建（vello_cpu 后端）。
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            core: ViewCore::new(),
            rasterizer: Box::new(CpuRasterizer::new()),
            cpu_thumbnail: CpuRasterizer::new(),
            cache: TileCache::new(budget_bytes),
            recent_pages: Vec::new(),
        }
    }

    /// 使用 wgpu 后端创建（桌面/WebGPU）。
    #[cfg(feature = "wgpu")]
    pub fn with_wgpu(budget_bytes: usize) -> Result<Self, TileSourceError> {
        let rasterizer = crate::raster::wgpu::WgpuRasterizer::new()?;
        Ok(Self {
            core: ViewCore::new(),
            rasterizer: Box::new(rasterizer),
            cpu_thumbnail: CpuRasterizer::new(),
            cache: TileCache::new(budget_bytes),
            recent_pages: Vec::new(),
        })
    }

    /// 记录本次要用的页；驻留页数超限时释放已解析的页面内容。
    fn touch_page(&mut self, page: u32) {
        if self.recent_pages.contains(&page) {
            return;
        }
        if self.recent_pages.len() >= MAX_RESIDENT_PAGES {
            self.core.session_mut().clear_page_cache();
            self.recent_pages.clear();
        }
        self.recent_pages.push(page);
    }

    /// 当前后端类型。
    pub fn backend(&self) -> crate::raster::BackendKind {
        self.rasterizer.backend()
    }

    /// 只读核心。
    pub fn core(&self) -> &ViewCore {
        &self.core
    }

    /// 可变核心（设置视口、缩放、高亮等）。
    pub fn core_mut(&mut self) -> &mut ViewCore {
        &mut self.core
    }

    /// 打开文档。
    pub fn open_bytes(&mut self, bytes: Vec<u8>) -> Result<usize, TileSourceError> {
        let count = self.core.open_bytes(bytes)?;
        self.cache.clear();
        self.recent_pages.clear();
        Ok(count)
    }

    /// 用已有字体打开文档（DOCX 排版需要字体在打开前就位）。
    pub fn open_bytes_with_fonts(
        &mut self,
        bytes: Vec<u8>,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) -> Result<usize, TileSourceError> {
        let count = self.core.open_bytes_with_fonts(bytes, fonts, fallback)?;
        self.cache.clear();
        self.recent_pages.clear();
        Ok(count)
    }

    /// 当前缓存。
    pub fn cache(&self) -> &TileCache {
        &self.cache
    }

    /// 可变缓存（合成帧用）。
    pub fn cache_mut(&mut self) -> &mut TileCache {
        &mut self.cache
    }

    /// 内容失效（字体注入等）。
    pub fn invalidate(&mut self) {
        self.core.invalidate();
        self.cache.clear();
        self.recent_pages.clear();
    }

    /// 设置内容代数；桌面端用它给每份文档分配互不相同的 tile URL 空间。
    pub fn set_generation(&mut self, generation: u64) {
        self.core.set_generation(generation);
    }

    /// 构建某一页，返回它是否缺字体。
    ///
    /// wasm 端没有系统字体兜底（`SharedFontProvider` 在 wasm 上不启用系统解析），
    /// Web 端据此提示用户加载本机字体。
    pub fn page_needs_fonts(&mut self, page: usize) -> bool {
        let Ok(page) = self.core.page(page) else {
            return false;
        };
        page.content.diagnostics.iter().any(|diagnostic| {
            matches!(
                diagnostic.code,
                ofdbox_folio::ir::DiagnosticCode::Font
                    | ofdbox_folio::ir::DiagnosticCode::MissingFont
            )
        })
    }

    /// 生成帧：补齐计划中缺失的 tile，并把新光栅化的区域加入脏区。
    pub fn plan_frame(&mut self) -> Result<RenderedFrame, TileSourceError> {
        let mut plan = self.core.plan();
        let mut tiles = Vec::with_capacity(plan.placements.len());
        let mut missing_dirty = Vec::new();
        for placement in &plan.placements {
            let tile = match self.cache.get(placement.key) {
                Some(tile) => tile,
                None => {
                    let Some(view) = self.core.tile_view(placement.key) else {
                        continue;
                    };
                    self.touch_page(placement.key.page);
                    let page = self.core.page(placement.key.page as usize)?;
                    let image = Arc::new(self.rasterizer.rasterize(&page, &view)?);
                    self.cache.insert(placement.key, Arc::clone(&image));
                    if let Some(rect) =
                        DirtyRect::new(placement.x, placement.y, placement.width, placement.height)
                    {
                        missing_dirty.push(rect);
                    }
                    image
                }
            };
            tiles.push((*placement, tile));
        }
        if !missing_dirty.is_empty() {
            let mut dirty = std::mem::take(&mut plan.dirty);
            dirty.extend(missing_dirty);
            plan.dirty = merge_dirty(dirty, plan.viewport_px);
        }
        Ok(RenderedFrame { plan, tiles })
    }

    /// 取一块 tile 的 PNG；`generation` 不匹配时返回 `None`（内容已失效）。
    pub fn tile_png(
        &mut self,
        key: TileKey,
        generation: u64,
    ) -> Result<Option<Vec<u8>>, TileSourceError> {
        if generation != self.core.generation() {
            return Ok(None);
        }
        let image = match self.cache.get(key) {
            Some(image) => image,
            None => {
                let Some(view) = self.core.tile_view(key) else {
                    return Ok(None);
                };
                self.touch_page(key.page);
                let page = self.core.page(key.page as usize)?;
                let image = Arc::new(self.rasterizer.rasterize(&page, &view)?);
                self.cache.insert(key, Arc::clone(&image));
                image
            }
        };
        Ok(Some(encode_png(&image)?))
    }

    /// 整页渲染成位图。
    ///
    /// Web 端在低倍率下整页只遍历一次场景，比逐块 tile 快好几倍（每块 tile 都要
    /// 重新遍历整页内容）；只有页面大到放不下时才退回 tile。
    pub fn render_page(&mut self, page: usize, dpi: f64) -> Result<TileImage, TileSourceError> {
        self.touch_page(page as u32);
        let page = self.core.page(page)?;
        Ok(self.cpu_thumbnail.rasterize_page(&page, dpi)?)
    }

    /// 渲染缩略图（不占 tile 缓存）。
    pub fn thumbnail(
        &mut self,
        page: usize,
        max_dimension: u32,
    ) -> Result<TileImage, TileSourceError> {
        self.touch_page(page as u32);
        let page = self.core.page(page)?;
        Ok(self
            .cpu_thumbnail
            .rasterize_thumbnail(&page, max_dimension)?)
    }
}

/// 默认 tile URL 前缀（自定义协议形式）。
pub const DEFAULT_TILE_BASE: &str = "ofdbox://tile";

/// 生成 tile URL（桌面自定义协议用）。
pub fn tile_uri(key: &TileKey, generation: u64) -> String {
    tile_uri_at(DEFAULT_TILE_BASE, key, generation)
}

/// 用指定前缀生成 tile URL。
///
/// 前缀由平台决定：webview 里必须写 `http://ofdbox.localhost/tile`——wry 在
/// Windows 上只把自定义协议改写成 `http(s)://<scheme>.localhost` 的形式拦截，
/// 直接用 `ofdbox://tile/...` 的请求根本不会进入回调；macOS/Linux 支持原生
/// 自定义协议，可以用 [`DEFAULT_TILE_BASE`]。
pub fn tile_uri_at(base: &str, key: &TileKey, generation: u64) -> String {
    format!(
        "{}/{}/{}/{}/{}.png?g={}",
        base.trim_end_matches('/'),
        key.page,
        key.dpi,
        key.col,
        key.row,
        generation
    )
}

/// 解析 tile URL；非法 URL 返回 `None`。
///
/// 同时接受三种写法：`ofdbox://tile/...`（macOS/Linux 与测试）、
/// `http://ofdbox.localhost/tile/...`（Windows 页面里的实际地址）以及
/// `ofdbox://localhost/tile/...`（wry 还原后交给回调的地址）。
pub fn parse_tile_uri(uri: &str) -> Option<(TileKey, u64)> {
    let rest = uri
        .strip_prefix("ofdbox://")
        .or_else(|| uri.strip_prefix("http://ofdbox.localhost/"))
        .or_else(|| uri.strip_prefix("https://ofdbox.localhost/"))?;
    // 自定义协议在 Windows 上会带上 `localhost` 主机名，这里统一剥掉。
    let rest = rest.strip_prefix("localhost/").unwrap_or(rest);
    let rest = rest.strip_prefix("tile/")?;
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let path = path.split('#').next()?;
    let mut parts = path.split('/');
    let page = parts.next()?.parse().ok()?;
    let dpi = parts.next()?.parse().ok()?;
    let col = parts.next()?.parse().ok()?;
    let row_file = parts.next()?;
    let row = row_file
        .strip_suffix(".png")
        .unwrap_or(row_file)
        .parse()
        .ok()?;
    let generation = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("g="))
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    Some((TileKey::new(page, dpi, col, row), generation))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_uri_round_trip() {
        let key = TileKey::new(3, 192, 2, 1);
        let uri = tile_uri(&key, 7);
        assert_eq!(uri, "ofdbox://tile/3/192/2/1.png?g=7");
        let (parsed, generation) = parse_tile_uri(&uri).expect("parse");
        assert_eq!(parsed, key);
        assert_eq!(generation, 7);
    }

    #[test]
    fn parse_accepts_webview_host_forms() {
        let key = TileKey::new(3, 192, 2, 1);
        // Windows 页面里实际请求的地址。
        assert_eq!(
            parse_tile_uri("http://ofdbox.localhost/tile/3/192/2/1.png?g=7"),
            Some((key, 7))
        );
        // wry 还原后交给自定义协议回调的地址。
        assert_eq!(
            parse_tile_uri("ofdbox://localhost/tile/3/192/2/1.png?g=7"),
            Some((key, 7))
        );
        // 平台无关的默认前缀。
        assert_eq!(
            parse_tile_uri("ofdbox://tile/3/192/2/1.png?g=7"),
            Some((key, 7))
        );
    }

    #[test]
    fn tile_uri_at_uses_the_given_base() {
        let key = TileKey::new(0, 96, 1, 2);
        assert_eq!(
            tile_uri_at("http://ofdbox.localhost/tile/", &key, 4),
            "http://ofdbox.localhost/tile/0/96/1/2.png?g=4"
        );
        assert_eq!(tile_uri(&key, 4), "ofdbox://tile/0/96/1/2.png?g=4");
    }

    #[test]
    fn parse_rejects_unknown_scheme() {
        assert!(parse_tile_uri("https://example.com/tile/0/96/0/0.png").is_none());
        assert!(parse_tile_uri("ofdbox://tile/bad").is_none());
        assert!(parse_tile_uri("ofdbox://localhost/other/0/96/0/0.png").is_none());
    }

    #[test]
    fn generation_mismatch_returns_none() {
        let mut source = TileSource::new(1 << 20);
        // 没打开文档，页尺寸为空；generation=0 但 tile_view 返回 None。
        assert!(
            source
                .tile_png(TileKey::new(0, 96, 0, 0), 0)
                .ok()
                .flatten()
                .is_none()
        );
        assert!(
            source
                .tile_png(TileKey::new(0, 96, 0, 0), 1)
                .ok()
                .flatten()
                .is_none()
        );
    }
}
