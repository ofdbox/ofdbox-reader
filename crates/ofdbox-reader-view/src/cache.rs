//! Tile cache: an LRU-evicted table of RGBA tiles.

use std::collections::HashMap;
use std::sync::Arc;

use crate::raster::TileImage;
use crate::tiles::TileKey;

/// Default cache budget in bytes. 512x512x4 is about 1 MB per tile.
pub const DEFAULT_TILE_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// Tile cache with a byte budget.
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
    /// Create a cache.
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            budget_bytes,
            bytes: 0,
            tick: 0,
        }
    }

    /// Bytes currently used.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Budget.
    pub fn budget_bytes(&self) -> usize {
        self.budget_bytes
    }

    /// Get a tile and refresh its LRU stamp.
    pub fn get(&mut self, key: TileKey) -> Option<Arc<TileImage>> {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let (image, used) = self.entries.get_mut(&key)?;
        *used = tick;
        Some(Arc::clone(image))
    }

    /// Whether the tile is cached (without refreshing LRU).
    pub fn contains(&self, key: TileKey) -> bool {
        self.entries.contains_key(&key)
    }

    /// Insert a tile; evicts the least recently used ones when over budget.
    pub fn insert(&mut self, key: TileKey, image: Arc<TileImage>) {
        self.tick = self.tick.wrapping_add(1);
        let size = image.bytes();
        if let Some((old, _)) = self.entries.insert(key, (Arc::clone(&image), self.tick)) {
            self.bytes = self.bytes.saturating_sub(old.bytes());
        }
        self.bytes += size;
        self.evict_to_budget();
    }

    /// Clear the cache.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    /// Drop all tiles of one page (after font loading or re-layout).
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
        // Budget covers exactly two tiles: the third one evicts the least recently used.
        let mut cache = TileCache::new(32);
        cache.insert(TileKey::new(0, 96, 0, 0), tile(1));
        cache.insert(TileKey::new(0, 96, 1, 0), tile(2));
        // Touch the first tile so the second becomes the least recently used.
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
