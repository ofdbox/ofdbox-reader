//! tile 缓存：按 LRU 淘汰的 RGBA tile 表。

use std::collections::HashMap;
use std::sync::Arc;

use crate::raster::TileImage;
use crate::tiles::TileKey;

/// 默认缓存预算（字节）。512×512×4 ≈ 1MB/块。
pub const DEFAULT_TILE_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// 带字节预算的 tile 缓存。
pub struct TileCache {
    entries: HashMap<TileKey, (Arc<TileImage>, u64)>,
    budget_bytes: usize,
    bytes: usize,
    tick: u64,
}

impl Default for TileCache {
    fn default() -> Self {
        Self::new(DEFAULT_TILE_BUDGET_BYTES)
    }
}

impl TileCache {
    /// 创建缓存。
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            budget_bytes,
            bytes: 0,
            tick: 0,
        }
    }

    /// 当前缓存占用的字节数。
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// 缓存条目数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 预算。
    pub fn budget_bytes(&self) -> usize {
        self.budget_bytes
    }

    /// 取 tile，并刷新 LRU 时间戳。
    pub fn get(&mut self, key: TileKey) -> Option<Arc<TileImage>> {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let (image, used) = self.entries.get_mut(&key)?;
        *used = tick;
        Some(Arc::clone(image))
    }

    /// 是否已有该 tile（不刷新 LRU）。
    pub fn contains(&self, key: TileKey) -> bool {
        self.entries.contains_key(&key)
    }

    /// 插入 tile；超出预算时按最久未用淘汰。
    pub fn insert(&mut self, key: TileKey, image: Arc<TileImage>) {
        self.tick = self.tick.wrapping_add(1);
        let size = image.bytes();
        if let Some((old, _)) = self.entries.insert(key, (Arc::clone(&image), self.tick)) {
            self.bytes = self.bytes.saturating_sub(old.bytes());
        }
        self.bytes += size;
        self.evict_to_budget();
    }

    /// 清空。
    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    /// 丢弃某一页的所有 tile（字体加载/页面重排后调用）。
    pub fn invalidate_page(&mut self, page: usize) {
        let page = page as u32;
        let stale: Vec<TileKey> = self
            .entries
            .keys()
            .copied()
            .filter(|key| key.page == page)
            .collect();
        for key in stale {
            if let Some((image, _)) = self.entries.remove(&key) {
                self.bytes = self.bytes.saturating_sub(image.bytes());
            }
        }
    }

    fn evict_to_budget(&mut self) {
        while self.bytes > self.budget_bytes && !self.entries.is_empty() {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(key, _)| *key)
            else {
                break;
            };
            if let Some((image, _)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(image.bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(value: u8) -> Arc<TileImage> {
        Arc::new(TileImage {
            width: 2,
            height: 2,
            data: vec![value; 16],
        })
    }

    #[test]
    fn get_refreshes_lru_order() {
        // 预算正好两块的字节数：第三块会挤掉最久未用的。
        let mut cache = TileCache::new(32);
        cache.insert(TileKey::new(0, 96, 0, 0), tile(1));
        cache.insert(TileKey::new(0, 96, 1, 0), tile(2));
        // 访问第一块，让第二块变成最久未用。
        assert!(cache.get(TileKey::new(0, 96, 0, 0)).is_some());
        cache.insert(TileKey::new(0, 96, 2, 0), tile(3));
        assert!(cache.contains(TileKey::new(0, 96, 0, 0)));
        assert!(!cache.contains(TileKey::new(0, 96, 1, 0)));
        assert!(cache.bytes() <= cache.budget_bytes());
    }

    #[test]
    fn invalidate_page_drops_only_that_page() {
        let mut cache = TileCache::new(1024);
        cache.insert(TileKey::new(0, 96, 0, 0), tile(1));
        cache.insert(TileKey::new(1, 96, 0, 0), tile(2));
        cache.invalidate_page(0);
        assert!(cache.contains(TileKey::new(1, 96, 0, 0)));
        assert!(!cache.contains(TileKey::new(0, 96, 0, 0)));
        assert_eq!(cache.bytes(), 16);
    }

    #[test]
    fn zero_budget_keeps_nothing() {
        let mut cache = TileCache::new(0);
        cache.insert(TileKey::new(0, 96, 0, 0), tile(1));
        assert!(cache.is_empty());
    }
}
