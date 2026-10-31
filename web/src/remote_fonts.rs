//! Web remote fonts: when HTTP (no secure context) cannot read local fonts, download built-in CJK subsets on demand.
//!
//! Compiled on wasm only; the desktop uses system fonts.
//!
//! Font sources (all SIL OFL 1.1; see `tools/subset_font.py` and `fonts/OFL.txt`):
//! - Song (serif): Noto Serif SC -> `ofdbox-song-gb2312.ttf`
//! - Hei (sans): Noto Sans SC -> `ofdbox-hei-gb2312.ttf`
//! - Kai (script): LXGW WenKai -> `ofdbox-kai-gb2312.ttf`
//!
//! Loaded on demand: only the families the document declares and local fonts do not cover.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use wasm_bindgen::JsCast as _;
use wasm_bindgen_futures::JsFuture;

/// Built-in font preset.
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

    /// Display name used in status messages.
    pub fn label(self) -> &'static str {
        match self {
            Self::Song => "宋体",
            Self::Hei => "黑体",
            Self::Kai => "楷体",
        }
    }
}

/// Downloaded font bytes (each preset is fetched once per session).
static CACHE: Mutex<Option<HashMap<Preset, Arc<[u8]>>>> = Mutex::new(None);

/// Fetch bytes by URL (built-in fonts and local-font blob URLs both go through here).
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

/// Decide which built-in presets are needed from the document's declared font names.
///
/// `font_names()` is available right after opening, so fonts do not need a render pass first.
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
        // Fall back to at least the Song preset when no known family is declared.
        needed.push(Preset::Song);
    }
    needed
}

/// Status message text: "Song/Hei".
pub fn describe(presets: &[Preset]) -> String {
    presets
        .iter()
        .map(|preset| preset.label())
        .collect::<Vec<_>>()
        .join("/")
}

/// Download the given presets on demand; returns `(aliases + bytes, fallback bytes)`.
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
    // Prefer the Song preset as fallback; otherwise use the first downloaded one.
    let fallback = presets
        .iter()
        .position(|preset| *preset == Preset::Song)
        .map(|index| Arc::clone(&fonts[index].1))
        .unwrap_or_else(|| Arc::clone(&fonts[0].1));
    Some((fonts, Some(fallback)))
}
