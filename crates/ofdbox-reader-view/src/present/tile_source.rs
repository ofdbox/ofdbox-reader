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

/// 显示核心 + 光栅后端 + tile 缓存。
pub struct TileSource {
    core: ViewCore,
    rasterizer: Box<dyn Rasterizer>,
    /// CPU 缩略图后端（缩略图固定走 CPU，不占 GPU 资源）。
    cpu_thumbnail: CpuRasterizer,
    cache: TileCache,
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
        })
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
                    let page = self.core.page(placement.key.page as usize)?;
                    let image = Arc::new(self.rasterizer.rasterize(&page, &view)?);
                    self.cache.insert(placement.key, Arc::clone(&image));
                    if let Some(rect) = DirtyRect::new(
                        placement.x,
                        placement.y,
                        placement.width,
                        placement.height,
                    ) {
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
                let page = self.core.page(key.page as usize)?;
                let image = Arc::new(self.rasterizer.rasterize(&page, &view)?);
                self.cache.insert(key, Arc::clone(&image));
                image
            }
        };
        Ok(Some(encode_png(&image)?))
    }

    /// 渲染缩略图（不占 tile 缓存）。
    pub fn thumbnail(
        &mut self,
        page: usize,
        max_dimension: u32,
    ) -> Result<TileImage, TileSourceError> {
        let page = self.core.page(page)?;
        Ok(self.cpu_thumbnail.rasterize_thumbnail(&page, max_dimension)?)
    }
}

/// 生成 tile URL（桌面自定义协议用）。
pub fn tile_uri(key: &TileKey, generation: u64) -> String {
    format!(
        "ofdbox://tile/{}/{}/{}/{}.png?g={}",
        key.page, key.dpi, key.col, key.row, generation
    )
}

/// 解析 tile URL；非法 URL 返回 `None`。
pub fn parse_tile_uri(uri: &str) -> Option<(TileKey, u64)> {
    let rest = uri.strip_prefix("ofdbox://tile/")?;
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
    fn parse_rejects_unknown_scheme() {
        assert!(parse_tile_uri("https://example.com/tile/0/96/0/0.png").is_none());
        assert!(parse_tile_uri("ofdbox://tile/bad").is_none());
    }

    #[test]
    fn generation_mismatch_returns_none() {
        let mut source = TileSource::new(1 << 20);
        // 没打开文档，页尺寸为空；generation=0 但 tile_view 返回 None。
        assert!(source.tile_png(TileKey::new(0, 96, 0, 0), 0).ok().flatten().is_none());
        assert!(source.tile_png(TileKey::new(0, 96, 0, 0), 1).ok().flatten().is_none());
    }
}
