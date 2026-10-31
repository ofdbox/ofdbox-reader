//! Web 端远程字体：HTTP（非安全上下文）拿不到本机字体时，按需下载内置中文子集。
//!
//! 只在 wasm 上编译；桌面端用系统字体，不参与这里。
//!
//! 字体来源（均为 SIL OFL 1.1，见 `tools/subset_font.py` 与 `fonts/OFL.txt`）：
//! - 宋体：Noto Serif SC → `ofdbox-song-gb2312.ttf`
//! - 黑体：Noto Sans SC  → `ofdbox-hei-gb2312.ttf`
//! - 楷体：霞鹜文楷（LXGW WenKai）→ `ofdbox-kai-gb2312.ttf`
//!
//! 按需加载：只下载文档真正声明、且本机字体里没有的那几种。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use wasm_bindgen::JsCast as _;
use wasm_bindgen_futures::JsFuture;

/// 内置字体种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Preset {
    Song,
    Hei,
    Kai,
}

impl Preset {
    fn url(self) -> &'static str {
        match self {
            Self::Song => "fonts/ofdbox-song-gb2312.ttf?v=1",
            Self::Hei => "fonts/ofdbox-hei-gb2312.ttf?v=1",
            Self::Kai => "fonts/ofdbox-kai-gb2312.ttf?v=1",
        }
    }

    fn aliases(self) -> &'static str {
        match self {
            Self::Song => {
                "宋体\nSimSun\n新宋体\nNSimSun\n宋体-简\nSongti SC\nSource Han Serif SC\nNoto Serif CJK SC\nNoto Serif SC\nOFDBox Song"
            }
            Self::Hei => {
                "黑体\nSimHei\n微软雅黑\nMicrosoft YaHei\n苹方\nPingFang SC\nSource Han Sans SC\nNoto Sans CJK SC\nNoto Sans SC\n等线\nDengXian\n黑体-简\nOFDBox Hei"
            }
            Self::Kai => {
                "楷体\nKaiTi\n楷体_GB2312\nKaiti SC\nLXGW WenKai\n霞鹜文楷\nKlee One\nOFDBox Kai"
            }
        }
    }

    /// 状态提示用的中文名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Song => "宋体",
            Self::Hei => "黑体",
            Self::Kai => "楷体",
        }
    }
}

/// 已下载的字体字节（同一次会话里每种只下载一次）。
static CACHE: Mutex<Option<HashMap<Preset, Arc<[u8]>>>> = Mutex::new(None);

/// 按 URL 拉取二进制（内置字体、本机字体的 blob URL 都走这里）。
pub async fn fetch_bytes(url: &str) -> Option<Vec<u8>> {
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

async fn load_one(preset: Preset) -> Option<Arc<[u8]>> {
    if let Some(bytes) = CACHE
        .lock()
        .expect("web font cache")
        .as_ref()
        .and_then(|cache| cache.get(&preset).cloned())
    {
        return Some(bytes);
    }
    let bytes: Arc<[u8]> = Arc::from(fetch_bytes(preset.url()).await?);
    CACHE
        .lock()
        .expect("web font cache")
        .get_or_insert_with(HashMap::new)
        .insert(preset, Arc::clone(&bytes));
    Some(bytes)
}

/// 根据文档声明的字体名决定需要哪些内置字体。
///
/// 文档打开后、渲染前就能拿到 `font_names()`，所以不需要先渲染一遍再补字体。
pub fn needed_presets(names: &[String]) -> Vec<Preset> {
    let mut needed: Vec<Preset> = Vec::new();
    for name in names {
        let key = name.to_lowercase();
        let preset = if key.contains('楷') || key.contains("kai") {
            Preset::Kai
        } else if key.contains('黑')
            || key.contains("hei")
            || key.contains("雅黑")
            || key.contains("yahei")
            || key.contains("苹方")
            || key.contains("pingfang")
            || key.contains("等线")
            || key.contains("dengxian")
            || key.contains("sans")
        {
            Preset::Hei
        } else if key.contains('宋')
            || key.contains("song")
            || key.contains("serif")
            || key.contains("ming")
        {
            Preset::Song
        } else {
            continue;
        };
        if !needed.contains(&preset) {
            needed.push(preset);
        }
    }
    if needed.is_empty() {
        // 文档没声明可识别字体时，至少给一份宋体兜底。
        needed.push(Preset::Song);
    }
    needed
}

/// 状态提示用：「宋体/黑体」。
pub fn describe(presets: &[Preset]) -> String {
    presets
        .iter()
        .map(|preset| preset.label())
        .collect::<Vec<_>>()
        .join("/")
}

/// 按需下载指定字体；返回 `(别名 + 字节, 兜底字体字节)`。
pub async fn load_presets(
    presets: &[Preset],
) -> Option<(Vec<(String, Arc<[u8]>)>, Option<Arc<[u8]>>)> {
    let mut fonts: Vec<(String, Arc<[u8]>)> = Vec::new();
    for preset in presets {
        if let Some(bytes) = load_one(*preset).await {
            fonts.push((preset.aliases().to_owned(), bytes));
        }
    }
    if fonts.is_empty() {
        return None;
    }
    // 兜底优先用宋体（中文通用），没下载宋体就用第一个。
    let fallback = presets
        .iter()
        .position(|preset| *preset == Preset::Song)
        .map(|index| Arc::clone(&fonts[index].1))
        .unwrap_or_else(|| Arc::clone(&fonts[0].1));
    Some((fonts, Some(fallback)))
}
