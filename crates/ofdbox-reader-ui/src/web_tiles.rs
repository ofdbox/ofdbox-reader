//! Web tile rendering: the display core rasterizes on demand in wasm and hands blob URLs to `<img>`.
//!
//! The desktop fetches images through the `ofdbox://` custom protocol (`http://ofdbox.localhost`
//! on Windows); browsers have no such channel, so the display core runs in wasm here: visible
//! tiles are rasterized by [`TileSource`] into PNGs and blob URLs, sharing the `<img>` path.
//!
//! Scheduling:
//! - `PageStage` hands the current visible plan to [`set_plan`] on every render;
//! - the queue is a stack (LIFO): tasks of the new viewport run first after scroll/zoom;
//! - [`step`] rasterizes one task at a time and first checks it is still in the plan,
//!   dropping it otherwise (many tasks go stale while scrolling);
//! - the caller triggers one repaint from the return value, then calls `step` again.
//!
//! Only active on wasm; other platforms build empty stubs so `PageStage` needs no branches.

use ofdbox_reader_view::{CompactLevel, TileKey};

/// One task to rasterize.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Job {
    /// Full-page render (much faster than per-tile at low zoom).
    Page {
        /// Page index.
        page: u32,
        /// Render DPI (clamped internally).
        dpi: u32,
    },
    /// One tile.
    Tile(TileKey),
}

/// Task id (dedup and staleness checks).
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn job_id(job: &Job) -> String {
    match job {
        Job::Tile(key) => format!("t/{}/{}/{}/{}", key.page, key.dpi, key.col, key.row),
        Job::Page { page, dpi } => format!("p/{page}/{dpi}"),
    }
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet, VecDeque};
    use std::sync::Arc;

    use ofdbox_reader_view::{TileKey, TileSource};

    use super::{CompactLevel, Job, job_id};

    /// Maximum tiles rendered by one batch step.
    const BATCH_TILES: usize = 32;

    /// Maximum blob URLs kept (each PNG is tens of KB; old positions are re-rasterized).
    ///
    /// Must cover one screen of visible tiles: at high zoom an A4 page can need 100+ tiles,
    /// and a smaller cap causes rasterize -> evict -> rasterize loops that freeze the main thread.
    const MAX_BLOB_TILES: usize = 256;

    /// Maximum full-page blobs kept (full-page rendering is much faster at low zoom).
    const MAX_BLOB_PAGES: usize = 6;

    /// DPI cap for full-page images.
    ///
    /// Full-page RGBA buffers grow with the square of DPI (A4 at 240 DPI is about 22 MB),
    /// and wasm memory never shrinks; low-zoom previews need less, tiles win when zoomed in.
    const PAGE_IMAGE_DPI_CAP: u32 = 160;

    struct Store {
        source: TileSource,
        generation: u64,
        /// `page/DPI/col/row` -> blob URL.
        urls: HashMap<String, String>,
        /// LRU order (front is least recently used).
        order: VecDeque<String>,
        /// `page/DPI` -> full-page blob URL.
        pages: HashMap<String, String>,
        page_order: VecDeque<String>,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
        /// Original bytes: DOCX layout happens at open time and must be redone when fonts change.
        bytes: Option<Vec<u8>>,
        /// Whether this is a DOCX (laid out at open time, so fonts must be ready first).
        docx: bool,
        /// Pending tasks (stack, LIFO: the newest viewport goes first).
        queue: Vec<Job>,
        /// Task ids already queued (dedup).
        queued: HashSet<String>,
        /// Task ids the viewport actually needs (stale ones are dropped before running).
        wanted: HashSet<String>,
    }

    thread_local! {
        static STORE: RefCell<Option<Store>> = const { RefCell::new(None) };
    }

    /// Detect DOCX by checking for `word/document.xml` inside the zip.
    ///
    /// DOCX has no embedded fonts and lays out at open time; the web build loads local fonts first.
    fn is_docx(bytes: &[u8]) -> bool {
        bytes
            .windows(b"word/document.xml".len())
            .any(|window| window == b"word/document.xml")
    }

    fn key_of(key: &TileKey) -> String {
        format!("{}/{}/{}/{}", key.page, key.dpi, key.col, key.row)
    }

    fn page_id(page: usize, dpi: u32) -> String {
        format!("{page}/{dpi}")
    }

    fn blob_url(png: &[u8]) -> Option<String> {
        let array = js_sys::Uint8Array::from(png);
        let parts = js_sys::Array::new();
        parts.push(&array.buffer());
        let options = web_sys::BlobPropertyBag::new();
        options.set_type("image/png");
        let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options).ok()?;
        web_sys::Url::create_object_url_with_blob(&blob).ok()
    }

    fn revoke(store: &mut Store) {
        for (_, url) in store.urls.drain() {
            web_sys::Url::revoke_object_url(&url).ok();
        }
        store.order.clear();
        for (_, url) in store.pages.drain() {
            web_sys::Url::revoke_object_url(&url).ok();
        }
        store.page_order.clear();
        store.queue.clear();
        store.queued.clear();
        store.wanted.clear();
    }

    /// Load a document; returns the content generation (0 means failure).
    pub fn install(bytes: Vec<u8>) -> Result<u64, String> {
        // Keep injected local fonts across documents to avoid re-authorizing/re-reading them.
        let (fonts, fallback) = STORE.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|store| (store.fonts.clone(), store.fallback.clone()))
                .unwrap_or_default()
        });
        let docx = is_docx(&bytes);
        let has_fonts = !fonts.is_empty();
        let mut source = TileSource::new(64 * 1024 * 1024);
        if docx && has_fonts {
            // Fonts are already available: lay out correctly at open time.
            source
                .open_bytes_with_fonts(bytes.clone(), fonts.clone(), fallback.clone())
                .map_err(|error| error.to_string())?;
        } else {
            source
                .open_bytes(bytes.clone())
                .map_err(|error| error.to_string())?;
        }
        let mut store = Store {
            source,
            generation: 0,
            urls: HashMap::new(),
            order: VecDeque::new(),
            pages: HashMap::new(),
            page_order: VecDeque::new(),
            fonts,
            fallback,
            bytes: Some(bytes),
            // DOCX without fonts: reopen with fonts once set_fonts arrives.
            docx,
            queue: Vec::new(),
            queued: HashSet::new(),
            wanted: HashSet::new(),
        };
        apply_fonts(&mut store);
        let generation = store.generation;
        STORE.with(|slot| {
            if let Some(mut old) = slot.borrow_mut().replace(store) {
                // Release all blobs of the old document.
                revoke(&mut old);
            }
        });
        Ok(generation)
    }

    fn apply_fonts(store: &mut Store) {
        let session = store.source.core_mut().session_mut();
        if let Some(fallback) = store.fallback.clone() {
            let _ = session.set_fallback_font_shared(fallback);
        }
        let _ = session.set_local_fonts_shared(store.fonts.clone());
        store.source.invalidate();
        store.generation = store.source.core().generation();
    }

    /// Current content generation.
    pub fn generation() -> u64 {
        STORE.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|store| store.generation)
                .unwrap_or(0)
        })
    }

    /// Inject local fonts (from Local Font Access) and invalidate existing tiles.
    ///
    /// DOCX was laid out at open time, so late fonts require a reopen; OFD/PDF only need invalidation.
    pub fn set_fonts(fonts: Vec<(String, Arc<[u8]>)>, fallback: Option<Arc<[u8]>>) {
        STORE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(store) = slot.as_mut() else {
                return;
            };
            store.fonts = fonts;
            store.fallback = fallback;
            if store.docx {
                // DOCX layout happened at open time: reopen when fonts change.
                let reopened = store.bytes.clone().map(|bytes| {
                    let mut source = TileSource::new(64 * 1024 * 1024);
                    source
                        .open_bytes_with_fonts(bytes, store.fonts.clone(), store.fallback.clone())
                        .map(|_| source)
                });
                match reopened {
                    Some(Ok(source)) => {
                        store.source = source;
                        store.generation = store.source.core().generation();
                    }
                    _ => apply_fonts(store),
                }
            } else {
                apply_fonts(store);
            }
            revoke(store);
        });
    }

    /// Blob URL of one tile; `None` before it is rasterized.
    pub fn url(key: &TileKey) -> Option<String> {
        STORE.with(|slot| {
            slot.borrow()
                .as_ref()
                .and_then(|store| store.urls.get(&key_of(key)).cloned())
        })
    }

    /// Blob URL of a full-page image; `None` before it is rendered.
    pub fn page_url(page: usize, dpi: u32) -> Option<String> {
        let dpi = dpi.min(PAGE_IMAGE_DPI_CAP);
        STORE.with(|slot| {
            slot.borrow()
                .as_ref()
                .and_then(|store| store.pages.get(&page_id(page, dpi)).cloned())
        })
    }

    /// Whether a page is missing fonts (wasm has no system fallback; prompt for local fonts).
    pub fn needs_fonts(page: usize) -> bool {
        STORE.with(|slot| {
            slot.borrow_mut()
                .as_mut()
                .map(|store| store.source.page_needs_fonts(page))
                .unwrap_or(false)
        })
    }

    /// Update the visible plan: record which tasks are still valid and push new ones.
    ///
    /// The stack is LIFO: `jobs` is sorted far-to-near by the caller, so
    /// the nearest tiles pop (and rasterize) first.
    pub fn set_plan(jobs: Vec<Job>, generation: u64) {
        STORE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(store) = slot.as_mut() else {
                return;
            };
            if store.generation != generation {
                return;
            }
            let mut wanted = HashSet::with_capacity(jobs.len());
            for job in jobs {
                let id = job_id(&job);
                if !wanted.insert(id.clone()) {
                    continue;
                }
                if store.queued.contains(&id) || store.cached(&job) {
                    continue;
                }
                store.queued.insert(id);
                store.queue.push(job);
            }
            store.wanted = wanted;
            // Prune occasionally so stale tasks do not grow the queue without bound.
            if store.queue.len() > store.wanted.len() * 4 + 64 {
                let wanted = &store.wanted;
                store.queue.retain(|job| wanted.contains(&job_id(job)));
                store.queued = store.queue.iter().map(job_id).collect();
            }
        });
    }

    /// Rasterize one task; returns whether a new blob was produced (the caller repaints on true).
    ///
    /// A popped task is checked against the current plan first: many go stale while scrolling,
    /// so they are dropped instead of rasterized for nothing.
    pub fn step(generation: u64) -> bool {
        STORE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(store) = slot.as_mut() else {
                return false;
            };
            if store.generation != generation {
                return false;
            }
            let limit = store.queue.len();
            let mut scanned = 0usize;
            while scanned <= limit {
                let Some(job) = store.queue.pop() else {
                    return false;
                };
                scanned += 1;
                let id = job_id(&job);
                store.queued.remove(&id);
                // Stale task: the viewport no longer needs it.
                if !store.wanted.contains(&id) {
                    continue;
                }
                if store.cached(&job) {
                    continue;
                }
                return store.render_with_batch(job);
            }
            false
        })
    }

    impl Store {
        /// Whether the task result is already cached.
        fn cached(&self, job: &Job) -> bool {
            match job {
                Job::Tile(key) => self.urls.contains_key(&key_of(key)),
                Job::Page { page, dpi } => self
                    .pages
                    .contains_key(&page_id(*page as usize, (*dpi).min(PAGE_IMAGE_DPI_CAP))),
            }
        }

        /// Rasterize a task; tile jobs batch the other wanted tiles of the same page/DPI.
        fn render_with_batch(&mut self, job: Job) -> bool {
            let Job::Tile(key) = job else {
                return self.render(job);
            };
            let mut keys = vec![key];
            while keys.len() < BATCH_TILES {
                let next = match self.queue.last() {
                    Some(Job::Tile(next)) => *next,
                    _ => break,
                };
                if next.page != key.page || next.dpi != key.dpi {
                    break;
                }
                let id = job_id(&Job::Tile(next));
                if !self.wanted.contains(&id) || self.urls.contains_key(&key_of(&next)) {
                    self.queue.pop();
                    self.queued.remove(&id);
                    continue;
                }
                self.queue.pop();
                self.queued.remove(&id);
                keys.push(next);
            }
            let Ok(batch) = self.source.tile_png_batch(&keys, self.generation) else {
                return false;
            };
            for (tile_key, png) in batch {
                let Some(url) = blob_url(&png) else {
                    continue;
                };
                let id = key_of(&tile_key);
                self.urls.insert(id.clone(), url);
                self.order.push_back(id);
            }
            self.evict_tiles();
            true
        }

        /// Rasterize one task and store it in the cache.
        fn render(&mut self, job: Job) -> bool {
            match job {
                Job::Tile(key) => {
                    let Ok(Some(png)) = self.source.tile_png(key, self.generation) else {
                        return false;
                    };
                    let Some(url) = blob_url(&png) else {
                        return false;
                    };
                    let id = key_of(&key);
                    self.urls.insert(id.clone(), url);
                    self.order.push_back(id);
                    self.evict_tiles();
                    true
                }
                Job::Page { page, dpi } => {
                    let dpi = dpi.min(PAGE_IMAGE_DPI_CAP);
                    let Ok(image) = self.source.render_page(page as usize, f64::from(dpi)) else {
                        return false;
                    };
                    let Ok(png) = ofdbox_reader_view::encode_png(&image) else {
                        return false;
                    };
                    let Some(url) = blob_url(&png) else {
                        return false;
                    };
                    let id = page_id(page as usize, dpi);
                    self.pages.insert(id.clone(), url);
                    self.page_order.push_back(id.clone());
                    self.evict_pages(&id);
                    true
                }
            }
        }

        /// LRU eviction, skipping tiles still in the plan (otherwise rasterize/evict loops).
        fn evict_tiles(&mut self) {
            let mut guard = 0usize;
            while self.order.len() > MAX_BLOB_TILES && guard <= self.order.len() {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                if self.wanted.contains(&format!("t/{oldest}")) {
                    self.order.push_back(oldest);
                    guard += 1;
                    continue;
                }
                if let Some(url) = self.urls.remove(&oldest) {
                    web_sys::Url::revoke_object_url(&url).ok();
                }
            }
        }

        /// Full-page eviction, skipping the page just produced.
        fn evict_pages(&mut self, keep: &str) {
            let mut guard = 0usize;
            while self.page_order.len() > MAX_BLOB_PAGES && guard <= self.page_order.len() {
                let Some(oldest) = self.page_order.pop_front() else {
                    break;
                };
                if oldest == keep {
                    self.page_order.push_back(oldest);
                    guard += 1;
                    continue;
                }
                if let Some(url) = self.pages.remove(&oldest) {
                    web_sys::Url::revoke_object_url(&url).ok();
                }
            }
        }
    }

    /// Invalidate content (called after a document switch or font injection).
    pub fn invalidate() {
        STORE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(store) = slot.as_mut() else {
                return;
            };
            store.source.invalidate();
            store.generation = store.source.core().generation();
            revoke(store);
        });
    }

    /// Set the scene compaction level and drop cached blobs.
    ///
    /// Returns whether anything changed, so the caller can repaint.
    pub fn set_compact_level(level: CompactLevel) -> bool {
        STORE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(store) = slot.as_mut() else {
                return false;
            };
            if store.source.core().compact_level() == level {
                return false;
            }
            store.source.set_compact_level(level);
            store.generation = store.source.core().generation();
            revoke(store);
            true
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use std::sync::Arc;

    use ofdbox_reader_view::TileKey;

    use super::Job;

    /// Non-wasm platforms have no blob channel (desktop uses a custom protocol); stubs only.
    pub fn install(_bytes: Vec<u8>) -> Result<u64, String> {
        Err("blob tiles are not supported on this platform".to_owned())
    }

    pub fn generation() -> u64 {
        0
    }

    pub fn set_fonts(_fonts: Vec<(String, Arc<[u8]>)>, _fallback: Option<Arc<[u8]>>) {}

    pub fn url(_key: &TileKey) -> Option<String> {
        None
    }

    pub fn page_url(_page: usize, _dpi: u32) -> Option<String> {
        None
    }

    pub fn needs_fonts(_page: usize) -> bool {
        false
    }

    pub fn set_plan(_jobs: Vec<Job>, _generation: u64) {}

    pub fn step(_generation: u64) -> bool {
        false
    }

    pub fn invalidate() {}

    /// Non-wasm platforms have no blob channel; nothing to do.
    pub fn set_compact_level(_level: super::CompactLevel) -> bool {
        false
    }
}

pub use imp::{
    generation, install, invalidate, needs_fonts, page_url, set_compact_level, set_fonts, set_plan,
    step, url,
};
