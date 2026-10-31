//! Web 端 tile 渲染：wasm 侧显示核心按需光栅化，再用 blob URL 交给 `<img>`。
//!
//! 桌面端通过 `ofdbox://`（Windows 上是 `http://ofdbox.localhost`）自定义协议取图，
//! 浏览器没有这个通道，所以这里把显示核心搬到 wasm 里：页面可见区域的 tile 由
//! [`TileSource`] 光栅化成 PNG，转成 blob URL 后和桌面端共用同一套 `<img>` 渲染。
//!
//! 任务调度：
//! - `PageStage` 每次渲染把「当前可见计划」交给 [`set_plan`]；
//! - 队列是**栈**（后进先出）：滚动/缩放后新视口的任务最先执行；
//! - [`step`] 每次只光栅化一个任务，执行前检查它是否仍在当前计划里，
//!   不在就丢弃（滑动过程中大量任务会过期）；
//! - 调用方根据返回值触发一次重绘，下一轮再 `step`。
//!
//! 只在 wasm 上生效；其它平台编译成空实现，方便 `PageStage` 无分支调用。

use ofdbox_reader_view::TileKey;

/// 一个待光栅化任务。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Job {
    /// 整页渲染（低倍率时比逐块 tile 快得多）。
    Page {
        /// 页索引。
        page: u32,
        /// 渲染 DPI（内部会再限幅）。
        dpi: u32,
    },
    /// 一块 tile。
    Tile(TileKey),
}

/// 任务 id（用于去重、判断是否过期）。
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

    use super::{Job, job_id};

    /// 同时保留的 blob URL 上限（每块 PNG 几十 KB，滚回旧位置时重新光栅化）。
    ///
    /// 要能覆盖「一屏可见 tile」：高倍率下 A4 一屏可能有 100+ 块，上限太小会
    /// 反复「光栅化 → 淘汰 → 再光栅化」，把主线程卡死。
    const MAX_BLOB_TILES: usize = 256;

    /// 同时保留的整页 blob 上限（低倍率整页渲染比逐块 tile 快得多）。
    const MAX_BLOB_PAGES: usize = 6;

    /// 整页图的 DPI 上限。
    ///
    /// 整页渲染的 RGBA 缓冲区随 DPI 平方增长（A4 在 240 DPI 下约 22MB），
    /// wasm 内存只增不减；低倍率预览没必要那么高，放大后走 tile 更清晰。
    const PAGE_IMAGE_DPI_CAP: u32 = 160;

    struct Store {
        source: TileSource,
        generation: u64,
        /// `页/DPI/列/行` → blob URL。
        urls: HashMap<String, String>,
        /// LRU 顺序（越靠前越久未用）。
        order: VecDeque<String>,
        /// `页/DPI` → 整页 blob URL。
        pages: HashMap<String, String>,
        page_order: VecDeque<String>,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
        /// 原始字节：DOCX 排版在打开时完成，字体变化时要重开一次。
        bytes: Option<Vec<u8>>,
        /// 是否是 DOCX（打开时就排版，字体必须在那之前就位）。
        docx: bool,
        /// 待光栅化任务（栈：后进先出，最新视口的请求最先做）。
        queue: Vec<Job>,
        /// 队列里已有的任务 id（去重）。
        queued: HashSet<String>,
        /// 当前视口真正需要的任务 id（执行前据此丢弃过期任务）。
        wanted: HashSet<String>,
    }

    thread_local! {
        static STORE: RefCell<Option<Store>> = const { RefCell::new(None) };
    }

    /// 判断是不是 DOCX（zip 里有 `word/document.xml`）。
    ///
    /// DOCX 没有内嵌字体，打开时就要排版；Web 端必须先拿到本机字体再打开。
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
        let blob =
            web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options).ok()?;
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

    /// 装载文档；返回内容代数（0 表示失败）。
    pub fn install(bytes: Vec<u8>) -> Result<u64, String> {
        // 换文档时保留已注入的本机字体，避免重新授权/重新读取。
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
            // 字体已经就位：打开时就把排版做对。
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
            // DOCX 且还没有字体：等 set_fonts 时用字体重开。
            docx,
            queue: Vec::new(),
            queued: HashSet::new(),
            wanted: HashSet::new(),
        };
        apply_fonts(&mut store);
        let generation = store.generation;
        STORE.with(|slot| {
            if let Some(mut old) = slot.borrow_mut().replace(store) {
                // 旧文档的 blob 全部释放。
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

    /// 当前内容代数。
    pub fn generation() -> u64 {
        STORE.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|store| store.generation)
                .unwrap_or(0)
        })
    }

    /// 注入本机字体（Local Font Access 读到的），并让已有 tile 失效。
    ///
    /// DOCX 是打开时就排版的，字体晚到必须用字体重开一次；OFD/PDF 只需要失效缓存。
    pub fn set_fonts(fonts: Vec<(String, Arc<[u8]>)>, fallback: Option<Arc<[u8]>>) {
        STORE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(store) = slot.as_mut() else {
                return;
            };
            store.fonts = fonts;
            store.fallback = fallback;
            if store.docx {
                // DOCX 排版在打开时完成：字体变了就重开一次。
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

    /// 取某块 tile 的 blob URL；还没光栅化时返回 `None`。
    pub fn url(key: &TileKey) -> Option<String> {
        STORE.with(|slot| {
            slot.borrow()
                .as_ref()
                .and_then(|store| store.urls.get(&key_of(key)).cloned())
        })
    }

    /// 取某一页整页图的 blob URL；还没渲染时返回 `None`。
    pub fn page_url(page: usize, dpi: u32) -> Option<String> {
        let dpi = dpi.min(PAGE_IMAGE_DPI_CAP);
        STORE.with(|slot| {
            slot.borrow()
                .as_ref()
                .and_then(|store| store.pages.get(&page_id(page, dpi)).cloned())
        })
    }

    /// 某一页是否缺字体（wasm 端没有系统字体兜底，需要提示加载本机字体）。
    pub fn needs_fonts(page: usize) -> bool {
        STORE.with(|slot| {
            slot.borrow_mut()
                .as_mut()
                .map(|store| store.source.page_needs_fonts(page))
                .unwrap_or(false)
        })
    }

    /// 更新「当前可见计划」：记录哪些任务还有效，并把新任务压栈。
    ///
    /// 栈是后进先出：`jobs` 由调用方按「远的在前、近的在后」排好序，
    /// 于是出栈时最近的 tile 最先光栅化。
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
            // 过期任务太多时清理一次，避免队列无限增长。
            if store.queue.len() > store.wanted.len() * 4 + 64 {
                let wanted = &store.wanted;
                store.queue.retain(|job| wanted.contains(&job_id(job)));
                store.queued = store.queue.iter().map(job_id).collect();
            }
        });
    }

    /// 光栅化一个任务；返回是否新产生了 blob（调用方据此触发重绘）。
    ///
    /// 出栈的任务先检查是否还在当前计划里：滑动过程中大量任务已经过期，
    /// 直接丢弃，不做无用光栅化。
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
                // 过期任务：当前视口已经不需要它了。
                if !store.wanted.contains(&id) {
                    continue;
                }
                if store.cached(&job) {
                    continue;
                }
                return store.render(job);
            }
            false
        })
    }

    impl Store {
        /// 任务结果是否已经在缓存里。
        fn cached(&self, job: &Job) -> bool {
            match job {
                Job::Tile(key) => self.urls.contains_key(&key_of(key)),
                Job::Page { page, dpi } => {
                    self.pages.contains_key(&page_id(*page as usize, (*dpi).min(PAGE_IMAGE_DPI_CAP)))
                }
            }
        }

        /// 光栅化一个任务并写入缓存。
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

        /// LRU 淘汰；当前计划里的 tile 不淘汰（否则会「刚生成就被淘汰」死循环）。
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

        /// 整页图淘汰；刚生成的这一页不淘汰。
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

    /// 内容失效（换文档/注入字体后由外部调用）。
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
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use std::sync::Arc;

    use ofdbox_reader_view::TileKey;

    use super::Job;

    /// 非 wasm 平台没有 blob 通道（桌面走自定义协议），一律返回空实现。
    pub fn install(_bytes: Vec<u8>) -> Result<u64, String> {
        Err("当前平台不支持 blob tile".to_owned())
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
}

pub use imp::{
    generation, install, invalidate, needs_fonts, page_url, set_fonts, step, set_plan, url,
};
