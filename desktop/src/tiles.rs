//! 桌面端 tile 服务：把显示核心挂到自定义协议上。
//!
//! 原生进程负责光栅化，webview 通过
//! `tile/{page}/{dpi}/{col}/{row}.png?g={generation}` 取图（Windows 上实际地址是
//! `http://ofdbox.localhost/...`，见 `main.rs` 里的协议注册），不再走整页
//! base64 data URL。UI 只按帧计划拼 `<img src>`，缓存与脏区都在这里处理。
//!
//! 说明：处理器运行在 webview 事件循环线程；tile 命中缓存时几乎零成本，
//! 未命中时会在该线程光栅化一块（后续可移到工作线程再 respond）。

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ofdbox_reader_view::{TileSource, parse_tile_uri};

thread_local! {
    static TILES: RefCell<Option<Arc<RefCell<TileSource>>>> = const { RefCell::new(None) };
}

/// 每份文档分配一个独立的代数区间。
///
/// tile URL 里带 `?g={generation}`，而浏览器按 URL 缓存（还标了 immutable）；
/// 如果每份文档都从 1 开始计数，打开第二个文档时会命中第一个文档的缓存图。
/// 这里每次装载都换一个新区间，字体注入等失效只在该区间内递增。
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
const GENERATION_STRIDE: u64 = 1 << 16;

/// 用一份文档初始化 tile 服务；返回页数。
///
/// 重复调用会替换当前文档。
pub fn install(bytes: Vec<u8>) -> Result<usize, String> {
    let mut source = TileSource::new(96 * 1024 * 1024);
    let pages = source
        .open_bytes(bytes)
        .map_err(|error| error.to_string())?;
    source.set_generation(NEXT_GENERATION.fetch_add(GENERATION_STRIDE, Ordering::Relaxed));
    TILES.with(|slot| {
        *slot.borrow_mut() = Some(Arc::new(RefCell::new(source)));
    });
    Ok(pages)
}

/// 当前是否已装载文档（测试与诊断用）。
#[allow(dead_code)]
pub fn is_ready() -> bool {
    TILES.with(|slot| slot.borrow().is_some())
}

/// 当前文档的内容代数（tile URL 里的 `g=`）。
///
/// 打开文档、注入字体后显示核心会递增它，UI 用新代数重新拼 tile URL，
/// 旧图既不会被浏览器缓存命中，也不会被服务端返回。
pub fn generation() -> u64 {
    TILES.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|source| source.borrow().core().generation())
            .unwrap_or(0)
    })
}

/// 处理一次 tile 请求，返回 PNG 字节。
///
/// 未知 URL / 文档未装载 / generation 不匹配时返回 `None`（由调用方回 404）。
pub fn serve(uri: &str) -> Option<Vec<u8>> {
    let (key, generation) = parse_tile_uri(uri)?;
    TILES.with(|slot| {
        let source = slot.borrow();
        let source = source.as_ref()?;
        let mut source = source.borrow_mut();
        source.tile_png(key, generation).ok().flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 生成一份 100×80 mm 的单页 OFD，避免测试依赖外部样例文件。
    fn tiny_ofd() -> Vec<u8> {
        use ofdbox_folio::ir::{FixedDocument, Page, PageInfo, Rect, Rotation, Scene, Size};

        let mut document = FixedDocument::default();
        document.pages.push(Page::new(
            PageInfo {
                media_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                crop_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                rotation: Rotation::None,
                label: None,
            },
            Scene {
                size: Size::new(100.0, 80.0),
                ..Scene::default()
            },
        ));
        ofdbox_folio::ofd::write_fixed(&document, &ofdbox_folio::ofd::OfdWriteOptions::default())
            .expect("生成 OFD")
    }

    /// 端到端验证「装载文档 → 拼 URL → 协议回调取图」这条链路，
    /// 包括 Windows 上 webview 实际请求的 `http://ofdbox.localhost/...` 形式。
    #[test]
    fn tile_service_serves_installed_document() {
        // 未装载文档时一律 404。
        assert!(!is_ready());
        assert!(serve("ofdbox://tile/0/96/0/0.png?g=0").is_none());

        let pages = install(tiny_ofd()).expect("装载文档");
        assert_eq!(pages, 1);
        assert!(is_ready());

        let generation = generation();
        let url = format!("http://ofdbox.localhost/tile/0/96/0/0.png?g={generation}");
        let png = serve(&url).expect("应返回 tile");
        assert!(png.starts_with(b"\x89PNG"), "应返回 PNG");

        // 代数不匹配（内容已失效）时返回 None，由调用方回 404。
        let stale = format!(
            "http://ofdbox.localhost/tile/0/96/0/0.png?g={}",
            generation + 1
        );
        assert!(serve(&stale).is_none());

        // 越界的 tile 也返回 None。
        let out_of_range = format!("http://ofdbox.localhost/tile/0/96/9/9.png?g={generation}");
        assert!(serve(&out_of_range).is_none());
    }
}
