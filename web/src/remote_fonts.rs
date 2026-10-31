//! Web 端远程字体：HTTP（非安全上下文）拿不到本机字体时，按需下载 GB2312 宋体子集。
//!
//! 只在 wasm 上编译；桌面端用系统字体，不参与这里。
//!
//! 字体来源：Noto Serif SC（SIL OFL 1.1）裁剪出的 GB2312 子集，见
//! `tools/subset_font.py`，产物随静态资源发布在 `fonts/` 下。

use std::sync::{Arc, Mutex};

use wasm_bindgen::JsCast as _;
use wasm_bindgen_futures::JsFuture;

/// 子集字体的相对路径。
///
/// 页面挂在 `base_path`（`/ofdbox/`）下，相对路径会解析到 `/ofdbox/fonts/...`；
/// 带版本号是为了配合服务端的 immutable 缓存。
const FONT_PATH: &str = "fonts/ofdbox-song-gb2312.ttf?v=1";

/// 注入时注册的别名：文档里常见的宋体名字都指向这份子集。
pub const ALIASES: &str = "宋体\nSimSun\n新宋体\nNSimSun\n宋体-简\nSongti SC\nSource Han Serif SC\nNoto Serif CJK SC\nNoto Serif SC\nOFDBox Song";

/// 已下载的字体字节（同一次会话里只下载/解码一次）。
static LOADED: Mutex<Option<Arc<[u8]>>> = Mutex::new(None);

/// 下载字体；失败返回 `None`（调用方继续走无字体兜底）。
pub async fn load() -> Option<Arc<[u8]>> {
    if let Some(bytes) = LOADED.lock().expect("web font cache").clone() {
        return Some(bytes);
    }

    let window = web_sys::window()?;
    let response = JsFuture::from(window.fetch_with_str(FONT_PATH))
        .await
        .ok()?;
    let response: web_sys::Response = response.dyn_into().ok()?;
    if !response.ok() {
        log::debug!("web font: HTTP {}", response.status());
        return None;
    }
    let buffer = JsFuture::from(response.array_buffer().ok()?).await.ok()?;
    let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
    log::debug!("web font: {} bytes", bytes.len());
    if bytes.len() < 1024 {
        return None;
    }
    let bytes: Arc<[u8]> = Arc::from(bytes);
    *LOADED.lock().expect("web font cache") = Some(Arc::clone(&bytes));
    Some(bytes)
}

/// 注入用的 (别名, 字节) 与最终兜底字体。
///
/// 同一份字节既注册成宋体别名，也当最终兜底：文档里没匹配到的字体（Arial、
/// 黑体……）都会用它渲染，保证文字不丢。
pub fn payload(bytes: Arc<[u8]>) -> (Vec<(String, Arc<[u8]>)>, Option<Arc<[u8]>>) {
    (
        vec![(ALIASES.to_owned(), Arc::clone(&bytes))],
        Some(bytes),
    )
}
