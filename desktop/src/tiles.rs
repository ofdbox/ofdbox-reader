//! 桌面端 tile 服务：把显示核心挂到 `ofdbox://` 自定义协议上。
//!
//! 过渡方案（M4）：原生进程负责光栅化，webview 通过
//! `ofdbox://tile/{page}/{dpi}/{col}/{row}.png?g={generation}` 取图，
//! 不再走 base64 data URL。拿到 PNG 后既可以继续 `<img>`，
//! 也可以按 `canvas2d Presenter` 的规则画进 canvas。
//!
//! 说明：处理器运行在 webview 事件循环线程；tile 命中缓存时几乎零成本，
//! 未命中时会在该线程光栅化一块（后续可移到工作线程再 respond）。

use std::cell::RefCell;
use std::sync::Arc;

use ofdbox_reader_view::{TileSource, parse_tile_uri};

thread_local! {
    static TILES: RefCell<Option<Arc<RefCell<TileSource>>>> = const { RefCell::new(None) };
}

/// 用一份文档初始化 tile 服务；返回页数。
///
/// 重复调用会替换当前文档。
pub fn install(bytes: Vec<u8>) -> Result<usize, String> {
    let mut source = TileSource::new(96 * 1024 * 1024);
    let pages = source.open_bytes(bytes).map_err(|error| error.to_string())?;
    TILES.with(|slot| {
        *slot.borrow_mut() = Some(Arc::new(RefCell::new(source)));
    });
    Ok(pages)
}

/// 当前是否已装载文档。
pub fn is_ready() -> bool {
    TILES.with(|slot| slot.borrow().is_some())
}

/// 给 webview 设置视口/缩放（可选；tile 按 URL 里的 DPI 渲染，不依赖此值）。
pub fn set_viewport(viewport_css: (f64, f64), dpr: f32) {
    TILES.with(|slot| {
        if let Some(source) = slot.borrow().as_ref() {
            source.borrow_mut().core_mut().set_viewport(viewport_css, dpr);
        }
    });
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

/// 生成当前文档的 tile URL（供 UI 拼 `<img src>`）。
pub fn tile_url(page: usize, dpi: u32, col: u32, row: u32) -> Option<String> {
    TILES.with(|slot| {
        let source = slot.borrow();
        let source = source.as_ref()?;
        let generation = source.borrow().core().generation();
        Some(ofdbox_reader_view::tile_uri(
            &ofdbox_reader_view::TileKey::new(page, dpi, col, row),
            generation,
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_without_document_is_none() {
        assert!(!is_ready());
        assert!(serve("ofdbox://tile/0/96/0/0.png?g=0").is_none());
        assert!(tile_url(0, 96, 0, 0).is_none());
    }
}
