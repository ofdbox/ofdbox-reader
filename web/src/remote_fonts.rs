//! Web 端远程字体：HTTP（非安全上下文）拿不到本机字体时，按需下载内置中文子集。
//!
//! 只在 wasm 上编译；桌面端用系统字体，不参与这里。
//!
//! 字体来源（均为 SIL OFL 1.1，见 `tools/subset_font.py` 与 `fonts/OFL.txt`）：
//! - 宋体：Noto Serif SC → `ofdbox-song-gb2312.ttf`
//! - 黑体：Noto Sans SC  → `ofdbox-hei-gb2312.ttf`
//! - 楷体：霞鹜文楷（LXGW WenKai）→ `ofdbox-kai-gb2312.ttf`

use std::sync::{Arc, Mutex};

use wasm_bindgen::JsCast as _;
use wasm_bindgen_futures::JsFuture;

/// 字体文件与注入别名。
///
/// 路径相对页面（`/ofdbox/`）；带版本号配合 nginx 的长缓存。
const FONTS: &[(&str, &str)] = &[
    (
        "fonts/ofdbox-song-gb2312.ttf?v=1",
        "宋体\nSimSun\n新宋体\nNSimSun\n宋体-简\nSongti SC\nSource Han Serif SC\nNoto Serif CJK SC\nNoto Serif SC\nOFDBox Song",
    ),
    (
        "fonts/ofdbox-hei-gb2312.ttf?v=1",
        "黑体\nSimHei\n微软雅黑\nMicrosoft YaHei\n苹方\nPingFang SC\nSource Han Sans SC\nNoto Sans CJK SC\nNoto Sans SC\n等线\nDengXian\n黑体-简\nOFDBox Hei",
    ),
    (
        "fonts/ofdbox-kai-gb2312.ttf?v=1",
        "楷体\nKaiTi\n楷体_GB2312\nKaiti SC\nLXGW WenKai\n霞鹜文楷\nKlee One\nOFDBox Kai",
    ),
];

/// 已下载的字体（同一次会话只下载/解码一次）。
static LOADED: Mutex<Option<Arc<(Vec<(String, Arc<[u8]>)>, Arc<[u8]>)>>> = Mutex::new(None);

async fn fetch_bytes(url: &str) -> Option<Vec<u8>> {
    let window = web_sys::window()?;
    let response = JsFuture::from(window.fetch_with_str(url)).await.ok()?;
    let response: web_sys::Response = response.dyn_into().ok()?;
    if !response.ok() {
        log::debug!("web font: {url} HTTP {}", response.status());
        return None;
    }
    let buffer = JsFuture::from(response.array_buffer().ok()?).await.ok()?;
    let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
    if bytes.len() < 1024 {
        return None;
    }
    log::debug!("web font: {url} {} bytes", bytes.len());
    Some(bytes)
}

/// 下载全部内置字体；返回 `(字体列表, 兜底字体字节)`。
///
/// 至少拿到宋体才算成功；黑体/楷体缺失时只影响对应字体的显示。
pub async fn load() -> Option<Arc<(Vec<(String, Arc<[u8]>)>, Arc<[u8]>)>> {
    if let Some(cached) = LOADED.lock().expect("web font cache").clone() {
        return Some(cached);
    }

    let mut fonts: Vec<(String, Arc<[u8]>)> = Vec::new();
    let mut fallback: Option<Arc<[u8]>> = None;
    for (index, (url, aliases)) in FONTS.iter().enumerate() {
        let Some(bytes) = fetch_bytes(url).await else {
            continue;
        };
        let bytes: Arc<[u8]> = Arc::from(bytes);
        if index == 0 {
            // 宋体同时作为最终兜底：未匹配的字体（Arial、仿宋……）都用它渲染。
            fallback = Some(Arc::clone(&bytes));
        }
        fonts.push(((*aliases).to_owned(), bytes));
    }

    let fallback = fallback?;
    let loaded: Arc<(Vec<(String, Arc<[u8]>)>, Arc<[u8]>)> = Arc::new((fonts, fallback));
    *LOADED.lock().expect("web font cache") = Some(Arc::clone(&loaded));
    Some(loaded)
}

/// 拆成注入用的 `(别名, 字节)` 与兜底字体。
pub fn payload(
    loaded: Arc<(Vec<(String, Arc<[u8]>)>, Arc<[u8]>)>,
) -> (Vec<(String, Arc<[u8]>)>, Option<Arc<[u8]>>) {
    let (fonts, fallback) = loaded.as_ref();
    (fonts.clone(), Some(Arc::clone(fallback)))
}
