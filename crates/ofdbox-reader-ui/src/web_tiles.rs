//! Web 端 tile 渲染：wasm 侧显示核心按需光栅化，再用 blob URL 交给 `<img>`。
//!
//! 桌面端通过 `ofdbox://`（Windows 上是 `http://ofdbox.localhost`）自定义协议取图，
//! 浏览器没有这个通道，所以这里把显示核心搬到 wasm 里：页面可见区域的 tile 由
//! [`TileSource`] 光栅化成 PNG，转成 blob URL 后和桌面端共用同一套 `<img>` 渲染。
//!
//! 只在 wasm 上生效；其它平台编译成空实现，方便 `PageStage` 无分支调用。

#[cfg(target_arch = "wasm32")]
mod imp {
    use std::cell::RefCell;
    use std::collections::{HashMap, VecDeque};
    use std::sync::Arc;

    use ofdbox_reader_view::{TileKey, TileSource};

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
        let id = format!("{page}/{dpi}");
        STORE.with(|slot| {
            slot.borrow()
                .as_ref()
                .and_then(|store| store.pages.get(&id).cloned())
        })
    }

    /// 确保某一页的整页图已渲染；返回是否新产生了图片。
    ///
    /// 整页只遍历一次场景，比逐块 tile 快好几倍，低倍率时优先走这条路。
    pub fn ensure_page(page: usize, dpi: u32, generation: u64) -> bool {
        let dpi = dpi.min(PAGE_IMAGE_DPI_CAP);
        STORE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(store) = slot.as_mut() else {
                return false;
            };
            if store.generation != generation {
                return false;
            }
            let id = format!("{page}/{dpi}");
            if store.pages.contains_key(&id) {
                store.page_order.retain(|item| item != &id);
                store.page_order.push_back(id);
                return false;
            }
            let Ok(image) = store.source.render_page(page, f64::from(dpi)) else {
                return false;
            };
            let Ok(png) = ofdbox_reader_view::encode_png(&image) else {
                return false;
            };
            let Some(url) = blob_url(&png) else {
                return false;
            };
            store.pages.insert(id.clone(), url);
            store.page_order.push_back(id.clone());
            // 淘汰旧页；刚生成的这一页不淘汰。
            let mut guard = 0usize;
            while store.page_order.len() > MAX_BLOB_PAGES && guard <= store.page_order.len() {
                let Some(oldest) = store.page_order.pop_front() else {
                    break;
                };
                if oldest == id {
                    store.page_order.push_back(oldest);
                    guard += 1;
                    continue;
                }
                if let Some(url) = store.pages.remove(&oldest) {
                    web_sys::Url::revoke_object_url(&url).ok();
                }
            }
            true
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

    /// 每次最多光栅化几块：wasm 是单线程，一次做太多会让页面卡住。
    const MAX_TILES_PER_CALL: usize = 3;

    /// 确保这些 tile 已光栅化；返回是否新产生了图片（用于触发重绘）。
    pub fn ensure(keys: &[TileKey], generation: u64) -> bool {
        STORE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(store) = slot.as_mut() else {
                return false;
            };
            if store.generation != generation {
                return false;
            }
            let mut changed = false;
            let mut rasterized = 0usize;
            for key in keys {
                let id = key_of(key);
                if store.urls.contains_key(&id) {
                    // 刷新 LRU。
                    store.order.retain(|item| item != &id);
                    store.order.push_back(id);
                    continue;
                }
                if rasterized >= MAX_TILES_PER_CALL {
                    // 剩下的留给下一帧（调用方会因 changed 触发重绘并再次进入）。
                    continue;
                }
                let Ok(Some(png)) = store.source.tile_png(*key, generation) else {
                    continue;
                };
                let Some(url) = blob_url(&png) else {
                    continue;
                };
                store.urls.insert(id.clone(), url);
                store.order.push_back(id);
                rasterized += 1;
                changed = true;
            }
            // LRU 淘汰；当前请求里的 tile 不淘汰，否则会「刚生成就被淘汰」死循环。
            let requested: std::collections::HashSet<String> = keys.iter().map(key_of).collect();
            let mut guard = 0usize;
            while store.order.len() > MAX_BLOB_TILES && guard <= store.order.len() {
                let Some(oldest) = store.order.pop_front() else {
                    break;
                };
                if requested.contains(&oldest) {
                    store.order.push_back(oldest);
                    guard += 1;
                    continue;
                }
                if let Some(url) = store.urls.remove(&oldest) {
                    web_sys::Url::revoke_object_url(&url).ok();
                }
            }
            changed
        })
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

    pub fn ensure_page(_page: usize, _dpi: u32, _generation: u64) -> bool {
        false
    }

    pub fn needs_fonts(_page: usize) -> bool {
        false
    }

    pub fn ensure(_keys: &[TileKey], _generation: u64) -> bool {
        false
    }

    pub fn invalidate() {}
}

pub use imp::{
    ensure, ensure_page, generation, install, invalidate, needs_fonts, page_url, set_fonts, url,
};
