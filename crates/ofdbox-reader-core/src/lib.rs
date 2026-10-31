//! 文档会话：打开 OFD/PDF/DOCX、维护当前页，并按需渲染为位图。
//!
//! 本 crate 不依赖任何 UI 框架，桌面端、移动端和以后的 Web 端共用。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use ofdbox_folio::fonts::SystemFonts;
use ofdbox_folio::ir::{
    Diagnostic, DiagnosticCode, FontError, FontProvider, FontRequest, Point, Selection, Size,
};

/// 页面矩形与文本位置，供 UI 做选择高亮。
pub use ofdbox_folio::ir::{Rect, TextPosition};

/// 文档大纲条目；沿用 Fixed IR 的定义，便于 UI 直接渲染树。
pub use ofdbox_folio::ir::OutlineItem;
/// 附件标识与元数据。
pub use ofdbox_folio::ir::{AttachmentId, AttachmentInfo};
use ofdbox_folio::render::{CpuRenderer, RasterTarget};
use ofdbox_folio::{Document as TextDocument, OpenOptions, SearchQuery};
use thiserror::Error;

/// 阅读器错误。
#[derive(Debug, Error)]
pub enum ReaderError {
    /// 文档或文本层错误。
    #[error("文档错误: {0}")]
    Text(#[from] ofdbox_folio::Error),
    /// 页面渲染失败。
    #[error("页面渲染失败: {0}")]
    Render(#[from] ofdbox_folio::render::RenderError),
    /// PNG 编码失败。
    #[error("PNG 编码失败: {0}")]
    Png(String),
    /// 文档里没有页面。
    #[error("文档没有页面")]
    EmptyDocument,
    /// 页码超出范围。
    #[error("页码越界: {0}")]
    PageOutOfRange(usize),
    /// 尚未打开文档。
    #[error("尚未打开文档")]
    NoDocument,
}

/// 一页的 PNG 渲染结果。
#[derive(Clone, Debug)]
pub struct RenderedPage {
    /// 像素宽度。
    pub width: u32,
    /// 像素高度。
    pub height: u32,
    /// PNG 编码后的数据。
    pub png: Vec<u8>,
    /// 渲染期间产生的诊断，例如单张图片无法解码、蒙版被降级。
    ///
    /// 这些诊断不影响整页输出；同一张图片只在首次解码失败时报告一次。
    pub diagnostics: Vec<Diagnostic>,
}

impl RenderedPage {
    /// 转成可直接用于 `<img src>` 的 data URL。
    pub fn data_url(&self) -> String {
        let mut url = String::with_capacity(32 + self.png.len() * 4 / 3);
        url.push_str("data:image/png;base64,");
        base64::engine::general_purpose::STANDARD.encode_string(&self.png, &mut url);
        url
    }
}

/// 一条跨页搜索结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHitInfo {
    /// 页面索引，从 0 开始。
    pub page: usize,
    /// 起始文本项。
    pub start_item: u32,
    /// 起始字符偏移。
    pub start_char: u32,
    /// 结束文本项。
    pub end_item: u32,
    /// 结束字符偏移。
    pub end_char: u32,
}

/// 缩略图渲染参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThumbnailOptions {
    /// 缩略图长边最大像素数。
    pub max_dimension: u32,
    /// 最大 DPI；小页面不会超过这个值。
    pub max_dpi: f64,
}

impl Default for ThumbnailOptions {
    fn default() -> Self {
        Self {
            max_dimension: 200,
            max_dpi: 30.0,
        }
    }
}

/// 字体匹配与最终兜底策略。
#[derive(Clone, Debug, PartialEq)]
pub struct FontMatchPolicy {
    /// 精确别名组，例如 SimSun / 宋体 / 新宋体。
    pub alias_groups: Vec<Vec<String>>,
    /// 名称包含关系回退，例如“小标宋体”包含“宋”。
    pub substring_fallbacks: Vec<(String, Vec<String>)>,
    /// 最终兜底字体，按优先级排列。
    pub final_fallback: Vec<String>,
}

impl Default for FontMatchPolicy {
    fn default() -> Self {
        Self {
            alias_groups: vec![
                vec![
                    "simsun".into(),
                    "宋体".into(),
                    "新宋体".into(),
                    "nsimsun".into(),
                ],
                vec!["microsoftyahei".into(), "微软雅黑".into(), "msyh".into()],
                vec!["simhei".into(), "黑体".into()],
                vec!["kaiti".into(), "楷体".into(), "楷体gb2312".into()],
                vec!["fangsong".into(), "仿宋".into(), "仿宋gb2312".into()],
                vec!["dengxian".into(), "等线".into()],
                vec![
                    "courier".into(),
                    "couriernew".into(),
                    "couriernewpsmt".into(),
                ],
                vec![
                    "fangsong".into(),
                    "仿宋".into(),
                    "仿宋gb2312".into(),
                    "仿宋_gb2312".into(),
                ],
            ],
            substring_fallbacks: vec![
                (
                    "宋".into(),
                    vec![
                        "simsun".into(),
                        "宋体".into(),
                        "nsimsun".into(),
                        "新宋体".into(),
                    ],
                ),
                ("黑".into(), vec!["simhei".into(), "黑体".into()]),
                (
                    "楷".into(),
                    vec!["kaiti".into(), "楷体".into(), "楷体gb2312".into()],
                ),
                (
                    "仿".into(),
                    vec!["fangsong".into(), "仿宋".into(), "仿宋gb2312".into()],
                ),
            ],
            final_fallback: vec![
                "SimSun".into(),
                "宋体".into(),
                "NSimSun".into(),
                "新宋体".into(),
                "FangSong".into(),
                "仿宋".into(),
                "KaiTi".into(),
                "楷体".into(),
                "SimHei".into(),
                "黑体".into(),
                "Microsoft YaHei".into(),
                "微软雅黑".into(),
                "Noto Sans CJK SC".into(),
                "PingFang SC".into(),
            ],
        }
    }
}

impl FontMatchPolicy {
    /// 归一化字体名：忽略大小写、空格、连字符和下划线。
    pub fn normalize(name: &str) -> String {
        name.chars()
            .filter(|ch| !ch.is_whitespace() && *ch != '-' && *ch != '_')
            .flat_map(char::to_lowercase)
            .collect()
    }

    /// 仅返回安全的精确别名，不包含“包含关系”回退。
    pub fn alias_keys(&self, key: &str) -> Vec<String> {
        let mut keys = vec![key.to_owned()];

        for group in &self.alias_groups {
            let normalized: Vec<String> = group.iter().map(|item| Self::normalize(item)).collect();
            if normalized.iter().any(|item| item == key) {
                keys.extend(normalized);
            }
        }

        keys
    }

    /// 平台加载字体时需要的候选名称，包括最终兜底。
    /// Expand exact and substring aliases for one font name.
    pub fn candidate_keys(&self, key: &str) -> Vec<String> {
        let mut keys = self.alias_keys(key);
        for (needle, aliases) in &self.substring_fallbacks {
            if key.contains(needle) {
                keys.extend(aliases.iter().map(|alias| Self::normalize(alias)));
            }
        }
        keys
    }

    pub fn wanted_keys(&self, names: &[String]) -> HashSet<String> {
        let mut wanted = HashSet::new();

        for name in names {
            let key = Self::normalize(name);
            wanted.extend(self.alias_keys(&key));

            for (needle, aliases) in &self.substring_fallbacks {
                if key.contains(needle) {
                    wanted.extend(aliases.iter().map(|alias| Self::normalize(alias)));
                }
            }
        }

        for fallback in &self.final_fallback {
            wanted.insert(Self::normalize(fallback));
        }

        wanted
    }
}

/// 已打开的文档。
pub struct ReaderDocument {
    text: TextDocument,
    renderer: CpuRenderer,
    fonts: SharedFontProvider,
    font_policy: FontMatchPolicy,
    missing_fonts: bool,
}

#[derive(Clone)]
struct SharedFontProvider {
    state: Arc<Mutex<FontState>>,
}

/// 把「换行分隔的别名 + 字节」整理成字体提供器用的映射。
fn font_map(fonts: Vec<(String, Arc<[u8]>)>) -> HashMap<String, Arc<[u8]>> {
    let mut map = HashMap::new();
    for (names, bytes) in fonts {
        for name in names
            .split('\n')
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            let key = FontMatchPolicy::normalize(name);
            if !key.is_empty() {
                map.insert(key, Arc::clone(&bytes));
            }
        }
    }
    map
}

struct FontState {
    fonts: HashMap<String, Arc<[u8]>>,
    policy: FontMatchPolicy,
    fallback: Option<Arc<[u8]>>,
    /// 按需解析系统字体。
    ///
    /// 只做「族名 → 字体文件」的映射并按需读取，不会像 fontdb 那样把整机字体
    /// 都扫一遍；内嵌字体的文档根本不会走到这里，缺字体的文档才真正读文件。
    system: Option<SystemFonts>,
}

impl SharedFontProvider {
    fn new() -> Self {        Self {
            state: Arc::new(Mutex::new(FontState {
                fonts: HashMap::new(),
                policy: FontMatchPolicy::default(),
                fallback: None,
                #[cfg(not(target_arch = "wasm32"))]
                system: Some(SystemFonts::new()),
                #[cfg(target_arch = "wasm32")]
                system: None,
            })),
        }
    }

    fn set_fonts(&self, fonts: HashMap<String, Arc<[u8]>>) {
        if let Ok(mut state) = self.state.lock() {
            state.fonts = fonts;
        }
    }

    fn set_policy(&self, policy: FontMatchPolicy) {
        if let Ok(mut state) = self.state.lock() {
            state.policy = policy;
        }
    }

    fn set_fallback(&self, fallback: Option<Arc<[u8]>>) {
        if let Ok(mut state) = self.state.lock() {
            state.fallback = fallback;
        }
    }
}

impl FontProvider for SharedFontProvider {
    fn load(&mut self, request: &FontRequest<'_>) -> Result<Option<Arc<[u8]>>, FontError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| FontError::new("字体状态锁失效"))?;
        // 1. 外部注入的字体（Web 端的本机字体、手动加载的字体）。
        if let Some(bytes) = lookup_local_font(&state.fonts, request, &state.policy) {
            return Ok(Some(bytes));
        }
        // 2. 系统字体：只读文档真正用到的那个文件。
        if let Some(system) = state.system.as_mut()
            && let Some(bytes) = system.load(request)?
        {
            return Ok(Some(bytes));
        }
        // 3. 显式设置的最终兜底字体。
        Ok(state.fallback.clone())
    }
}

impl ReaderError {
    /// 文档需要密码才能打开。
    pub fn is_password_required(&self) -> bool {
        matches!(
            self,
            Self::Text(ofdbox_folio::Error::Pdf(
                ofdbox_folio::pdf::PdfError::PasswordRequired
            ))
        )
    }

    /// 提供的密码不正确。
    pub fn is_password_incorrect(&self) -> bool {
        matches!(
            self,
            Self::Text(ofdbox_folio::Error::Pdf(
                ofdbox_folio::pdf::PdfError::PasswordIncorrect
            ))
        )
    }
}

impl ReaderDocument {
    /// 从内存字节打开 OFD、PDF 或 DOCX 文档，格式按内容探测。
    pub fn open_bytes(bytes: Vec<u8>) -> Result<Self, ReaderError> {
        Self::open_bytes_with_password(bytes, None)
    }

    /// 打开加密文档时提供密码。
    pub fn open_bytes_with_password(
        bytes: Vec<u8>,
        password: Option<&str>,
    ) -> Result<Self, ReaderError> {
        Self::open_with_fonts(bytes, password, None)
    }

    /// 用已有字体打开文档。
    ///
    /// DOCX 在打开时就要排版（Flow → Fixed），字体必须在那之前注入；否则排版结果
    /// 里就是缺字形的，事后注入字体也不会重新排版。
    pub fn open_bytes_with_fonts(
        bytes: Vec<u8>,
        password: Option<&str>,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) -> Result<Self, ReaderError> {
        Self::open_with_fonts(bytes, password, Some((fonts, fallback)))
    }

    fn open_with_fonts(
        bytes: Vec<u8>,
        password: Option<&str>,
        fonts: Option<(Vec<(String, Arc<[u8]>)>, Option<Arc<[u8]>>)>,
    ) -> Result<Self, ReaderError> {
        let provider = SharedFontProvider::new();
        if let Some((fonts, fallback)) = fonts {
            provider.set_fonts(font_map(fonts));
            provider.set_fallback(fallback);
        }
        let text = TextDocument::open_bytes(
            bytes,
            OpenOptions {
                font_provider: Some(Box::new(provider.clone())),
                password: password.map(str::to_owned),
                ..OpenOptions::default()
            },
        )?;
        if text.page_count() == 0 {
            return Err(ReaderError::EmptyDocument);
        }
        Ok(Self {
            text,
            renderer: CpuRenderer::with_defaults(),
            fonts: provider,
            font_policy: FontMatchPolicy::default(),
            missing_fonts: false,
        })
    }

    /// 收集文档声明的字体名称，供 Web 端查询本机字体。
    pub fn font_names(&mut self) -> Result<Vec<String>, ReaderError> {
        Ok(self.text.font_names()?)
    }

    /// 注入本机字体。`names` 用换行分隔 family/fullName/postscriptName。
    pub fn set_local_fonts(&mut self, fonts: Vec<(String, Vec<u8>)>) {
        self.set_local_fonts_shared(
            fonts
                .into_iter()
                .map(|(names, bytes)| (names, Arc::from(bytes)))
                .collect(),
        );
    }

    /// 注入本机字体（共享字节）。
    ///
    /// 桌面端同时存在「文本会话」和「tile 显示核心」两份文档，字体字节用
    /// [`Arc`] 共享后只占一份内存，不必为了两边都能渲染而复制整套 CJK 字体。
    pub fn set_local_fonts_shared(&mut self, fonts: Vec<(String, Arc<[u8]>)>) {
        self.fonts.set_fonts(font_map(fonts));
        self.text.clear_cache();
        self.missing_fonts = false;
    }

    /// 设置字体匹配策略。
    pub fn set_font_policy(&mut self, policy: FontMatchPolicy) {
        self.font_policy = policy.clone();
        self.fonts.set_policy(policy);
        self.text.clear_cache();
    }

    /// 当前字体匹配策略。
    pub fn font_policy(&self) -> &FontMatchPolicy {
        &self.font_policy
    }

    /// 设置最终兜底字体。仅在文字带有 Unicode 信息时使用。
    pub fn set_fallback_font(&mut self, bytes: Vec<u8>) {
        self.set_fallback_font_shared(Arc::from(bytes));
    }

    /// 设置最终兜底字体（共享字节）。
    pub fn set_fallback_font_shared(&mut self, bytes: Arc<[u8]>) {
        self.fonts.set_fallback(Some(bytes));
        self.text.clear_cache();
        self.missing_fonts = false;
    }

    /// 清除最终兜底字体。
    pub fn clear_fallback_font(&mut self) {
        self.fonts.set_fallback(None);
        self.text.clear_cache();
        self.missing_fonts = false;
    }

    /// 释放已解析的页面内容。
    ///
    /// 图片型文档（扫描件、报纸）单页解码结果可达几十 MB；生成缩略图会把每页
    /// 内容都读进缓存，不主动释放的话「打开一个 8 页文档」就能占几百 MB。
    /// 之后需要时（命中测试、渲染、搜索）会按需重新解析。
    pub fn clear_page_cache(&mut self) {
        self.text.clear_cache();
    }

    /// 释放渲染器的图片/字体缓存（默认上限 64 MB，只影响后续渲染速度）。
    pub fn clear_render_caches(&mut self) {
        self.renderer.clear_caches();
    }

    /// 页面数量。
    pub fn page_count(&self) -> usize {
        self.text.page_count()
    }

    /// 文档大纲。
    pub fn outline(&self) -> &[OutlineItem] {
        &self.text.info().outline
    }

    /// 文档附件。
    pub fn attachments(&self) -> &[AttachmentInfo] {
        self.text.attachments()
    }

    /// 读取附件内容。
    pub fn attachment_bytes(&mut self, id: AttachmentId) -> Result<Vec<u8>, ReaderError> {
        Ok(self.text.attachment_bytes(id)?.to_vec())
    }

    /// 页面尺寸（毫米）。
    /// 页面尺寸（毫米）。
    ///
    /// 只读页面信息、不加载页面内容：打开大文档时连续滚动需要一次性拿到所有
    /// 页面尺寸，逐页加载内容会让打开耗时随页数线性增长（135 页 PDF 可达数秒）。
    pub fn page_size(&mut self, index: usize) -> Result<(f64, f64), ReaderError> {
        let size = self.text.page_info(index)?.display_size();
        Ok((size.width, size.height))
    }

    /// 命中测试：页面坐标（毫米，左上角原点）落在哪个字符上。
    pub fn hit_test(
        &mut self,
        page: usize,
        x: f64,
        y: f64,
    ) -> Result<Option<TextPosition>, ReaderError> {
        Ok(self.text.hit_test(page, Point::new(x, y))?)
    }

    /// 按锚点与焦点取选择文本。
    pub fn selection_text_between(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<String, ReaderError> {
        Ok(self.text.selection_text(&Selection { anchor, focus })?)
    }

    /// 选择覆盖的页面矩形（毫米）。
    pub fn selection_rects_between(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<Vec<(usize, Vec<Rect>)>, ReaderError> {
        let pages = self.text.selection_rects(&Selection { anchor, focus })?;
        Ok(pages
            .into_iter()
            .map(|page| (page.page, page.rects))
            .collect())
    }

    /// 读取一页的纯文本。
    pub fn page_text(&mut self, index: usize) -> Result<String, ReaderError> {
        Ok(self.text.page_text(index)?)
    }

    /// 跨页搜索。
    pub fn search(&mut self, query: &str) -> Result<Vec<SearchHitInfo>, ReaderError> {
        let query = SearchQuery {
            text: query.to_owned(),
            case_sensitive: false,
            whole_word: false,
        };
        let hits = self.text.search_all(&query)?;
        Ok(hits
            .into_iter()
            .map(|hit| SearchHitInfo {
                page: hit.range.start.page,
                start_item: hit.range.start.item,
                start_char: hit.range.start.char_offset,
                end_item: hit.range.end.item,
                end_char: hit.range.end.char_offset,
            })
            .collect())
    }

    /// 按页面字符偏移执行跨页选择。
    pub fn selection_text(
        &mut self,
        start_page: usize,
        start_char: u32,
        end_page: usize,
        end_char: u32,
    ) -> Result<String, ReaderError> {
        let start = self.text.text_position(start_page, start_char)?;
        let end = self.text.text_position(end_page, end_char)?;
        let selection = Selection {
            anchor: start,
            focus: end,
        };
        Ok(self.text.selection_text(&selection)?)
    }

    /// 渲染指定页。
    pub fn render_page(&mut self, index: usize, dpi: f64) -> Result<RenderedPage, ReaderError> {
        let page = self.load_page(index)?;
        self.render_loaded(&page, dpi)
    }

    /// 渲染指定页为缩略图，按页面尺寸计算 DPI，使长边不超过 `max_dimension`。
    pub fn render_thumbnail(
        &mut self,
        index: usize,
        thumbnail: ThumbnailOptions,
    ) -> Result<RenderedPage, ReaderError> {
        let page = self.load_page(index)?;
        let dpi = thumbnail_dpi(page.display_size(), thumbnail);
        self.render_loaded(&page, dpi)
    }

    /// 页面内容树。
    ///
    /// 显示核心用它在自己的光栅器上按任意区域/DPI 渲染；页面只解析一次，之后走缓存。
    pub fn page(
        &mut self,
        index: usize,
    ) -> Result<Arc<ofdbox_folio::ir::Page>, ReaderError> {
        self.load_page(index)
    }

    fn load_page(&mut self, index: usize) -> Result<Arc<ofdbox_folio::ir::Page>, ReaderError> {
        if index >= self.page_count() {
            return Err(ReaderError::PageOutOfRange(index));
        }
        Ok(self.text.page(index)?)
    }

    fn render_loaded(
        &mut self,
        page: &ofdbox_folio::ir::Page,
        dpi: f64,
    ) -> Result<RenderedPage, ReaderError> {
        let mut target = RasterTarget::from_size(page.display_size(), dpi)?;
        let result = self.renderer.render_page(page, &mut target);
        // 无论成功与否都取走诊断，避免残留到下一页。
        let diagnostics = self.renderer.take_report().diagnostics;
        result?;
        self.missing_fonts = page.content.diagnostics.iter().any(|diagnostic| {
            matches!(
                diagnostic.code,
                DiagnosticCode::Font | DiagnosticCode::MissingFont
            )
        });
        encode_png(&target, diagnostics)
    }

    /// 最近一次构建页面时是否缺少字体。
    pub fn has_missing_fonts(&self) -> bool {
        self.missing_fonts
    }
}

fn encode_png(
    target: &RasterTarget,
    diagnostics: Vec<Diagnostic>,
) -> Result<RenderedPage, ReaderError> {
    let width = u32::from(target.width());
    let height = u32::from(target.height());
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| ReaderError::Png(error.to_string()))?;
        writer
            .write_image_data(target.data())
            .map_err(|error| ReaderError::Png(error.to_string()))?;
    }
    Ok(RenderedPage {
        width,
        height,
        png,
        diagnostics,
    })
}

fn thumbnail_dpi(size: Size, options: ThumbnailOptions) -> f64 {
    let max_dpi = if options.max_dpi.is_finite() {
        options.max_dpi.clamp(1.0, 600.0)
    } else {
        30.0
    };

    let max_mm = size.width.max(size.height);
    if !(max_mm.is_finite() && max_mm > 0.0) {
        return max_dpi;
    }

    let max_dimension = options.max_dimension.clamp(16, 2048);
    let dpi_by_size = f64::from(max_dimension) * 25.4 / max_mm;
    dpi_by_size.min(max_dpi).max(1.0)
}

fn lookup_local_font(
    fonts: &HashMap<String, Arc<[u8]>>,
    request: &FontRequest<'_>,
    policy: &FontMatchPolicy,
) -> Option<Arc<[u8]>> {
    let mut candidates = Vec::new();

    for name in [request.family_name, request.font_name]
        .into_iter()
        .flatten()
    {
        candidates.push(FontMatchPolicy::normalize(name));
    }

    if let Some(file) = request.font_file {
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        candidates.push(FontMatchPolicy::normalize(stem));
    }

    for key in candidates.into_iter().filter(|key| !key.is_empty()) {
        for alias in policy.candidate_keys(&key) {
            if let Some(bytes) = fonts.get(&alias) {
                return Some(Arc::clone(bytes));
            }
        }
    }

    None
}
/// 一次阅读会话。
pub struct ReaderSession {
    document: Option<ReaderDocument>,
    current: usize,
    dpi: f64,
    thumbnail_options: ThumbnailOptions,
    font_policy: FontMatchPolicy,
}

impl Default for ReaderSession {
    fn default() -> Self {
        Self {
            document: None,
            current: 0,
            dpi: 144.0,
            thumbnail_options: ThumbnailOptions::default(),
            font_policy: FontMatchPolicy::default(),
        }
    }
}

impl ReaderSession {
    /// 释放已解析的页面内容（图片型文档单页可达几十 MB）。
    pub fn clear_page_cache(&mut self) {
        if let Some(document) = self.document.as_mut() {
            document.clear_page_cache();
        }
    }

    /// 释放渲染器缓存（图片解码结果与字体，默认上限 64 MB）。
    pub fn clear_render_caches(&mut self) {
        if let Some(document) = self.document.as_mut() {
            document.clear_render_caches();
        }
    }

    /// 打开文档，返回页数。
    pub fn open_bytes(&mut self, bytes: Vec<u8>) -> Result<usize, ReaderError> {
        self.open_bytes_with_password(bytes, None)
    }

    /// 打开加密文档，返回页数。
    pub fn open_bytes_with_password(
        &mut self,
        bytes: Vec<u8>,
        password: Option<&str>,
    ) -> Result<usize, ReaderError> {
        let mut document = ReaderDocument::open_bytes_with_password(bytes, password)?;
        let count = document.page_count();
        document.set_font_policy(self.font_policy.clone());
        self.document = Some(document);
        self.current = 0;
        Ok(count)
    }

    /// 用已有字体打开文档（DOCX 排版需要字体在打开前就位）。
    pub fn open_bytes_with_fonts(
        &mut self,
        bytes: Vec<u8>,
        password: Option<&str>,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) -> Result<usize, ReaderError> {
        let mut document = ReaderDocument::open_bytes_with_fonts(bytes, password, fonts, fallback)?;
        let count = document.page_count();
        document.set_font_policy(self.font_policy.clone());
        self.document = Some(document);
        self.current = 0;
        Ok(count)
    }

    /// 是否已打开文档。
    pub fn is_open(&self) -> bool {
        self.document.is_some()
    }

    /// 页数。
    pub fn page_count(&self) -> usize {
        self.document.as_ref().map_or(0, ReaderDocument::page_count)
    }

    /// 文档大纲；未打开文档时为空。
    pub fn outline(&self) -> &[OutlineItem] {
        self.document
            .as_ref()
            .map_or(&[], |document| document.outline())
    }

    /// 文档附件；未打开文档时为空。
    pub fn attachments(&self) -> &[AttachmentInfo] {
        self.document
            .as_ref()
            .map_or(&[], |document| document.attachments())
    }

    /// 读取附件内容。
    pub fn attachment_bytes(&mut self, id: AttachmentId) -> Result<Vec<u8>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.attachment_bytes(id)
    }

    /// 页面尺寸（毫米）。
    pub fn page_size(&mut self, index: usize) -> Result<(f64, f64), ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.page_size(index)
    }

    /// 取页面内容树，供显示核心按区域/DPI 自行光栅化。
    pub fn page(
        &mut self,
        index: usize,
    ) -> Result<Arc<ofdbox_folio::ir::Page>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.page(index)
    }

    /// 一次性取出全部页面尺寸（毫米），供显示核心做连续滚动布局。
    pub fn page_sizes(&mut self) -> Result<Vec<(f64, f64)>, ReaderError> {
        let count = self.page_count();
        let mut sizes = Vec::with_capacity(count);
        for index in 0..count {
            sizes.push(self.page_size(index)?);
        }
        Ok(sizes)
    }

    /// 命中测试：页面坐标（毫米，左上角原点）落在哪个字符上。
    pub fn hit_test(
        &mut self,
        page: usize,
        x: f64,
        y: f64,
    ) -> Result<Option<TextPosition>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.hit_test(page, x, y)
    }

    /// 按锚点与焦点取选择文本。
    pub fn selection_text_between(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<String, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.selection_text_between(anchor, focus)
    }

    /// 选择覆盖的页面矩形（毫米）。
    pub fn selection_rects_between(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<Vec<(usize, Vec<Rect>)>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.selection_rects_between(anchor, focus)
    }

    /// 当前页索引（从 0 开始）。
    pub fn current_page(&self) -> usize {
        self.current
    }

    /// 设置当前页。
    pub fn set_page(&mut self, index: usize) -> Result<(), ReaderError> {
        let count = self.page_count();
        if index >= count {
            return Err(ReaderError::PageOutOfRange(index));
        }
        self.current = index;
        Ok(())
    }

    /// 下一页；已经是最后一页时返回 `false`。
    pub fn next_page(&mut self) -> bool {
        if self.current + 1 < self.page_count() {
            self.current += 1;
            true
        } else {
            false
        }
    }

    /// 上一页；已经是第一页时返回 `false`。
    pub fn prev_page(&mut self) -> bool {
        if self.current > 0 {
            self.current -= 1;
            true
        } else {
            false
        }
    }

    /// 渲染当前页。
    pub fn render_current(&mut self) -> Result<RenderedPage, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.render_page(self.current, self.dpi)
    }

    /// 渲染指定页（与当前页同一 DPI），用于连续滚动视图。
    pub fn render_page(&mut self, index: usize) -> Result<RenderedPage, ReaderError> {
        let count = self.page_count();
        if index >= count {
            return Err(ReaderError::PageOutOfRange(index));
        }
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.render_page(index, self.dpi)
    }

    /// 渲染指定页为缩略图（固定 30 DPI）。
    pub fn render_thumbnail(&mut self, index: usize) -> Result<RenderedPage, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.render_thumbnail(index, self.thumbnail_options)
    }

    /// 当前文档声明的字体名称。
    pub fn has_missing_fonts(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(ReaderDocument::has_missing_fonts)
    }

    /// 跨页搜索。
    pub fn search(&mut self, query: &str) -> Result<Vec<SearchHitInfo>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.search(query)
    }

    /// 按页面字符偏移执行跨页选择。
    pub fn selection_text(
        &mut self,
        start_page: usize,
        start_char: u32,
        end_page: usize,
        end_char: u32,
    ) -> Result<String, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.selection_text(start_page, start_char, end_page, end_char)
    }

    /// 读取一页纯文本。
    pub fn page_text(&mut self, index: usize) -> Result<String, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.page_text(index)
    }

    pub fn font_names(&mut self) -> Result<Vec<String>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.font_names()
    }

    /// 注入本机字体。
    pub fn set_local_fonts(&mut self, fonts: Vec<(String, Vec<u8>)>) -> Result<(), ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.set_local_fonts(fonts);
        Ok(())
    }

    /// 注入本机字体（共享字节，桌面端两份文档共用同一份字体数据）。
    pub fn set_local_fonts_shared(
        &mut self,
        fonts: Vec<(String, Arc<[u8]>)>,
    ) -> Result<(), ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.set_local_fonts_shared(fonts);
        Ok(())
    }

    pub fn set_font_policy(&mut self, policy: FontMatchPolicy) {
        self.font_policy = policy.clone();
        if let Some(document) = self.document.as_mut() {
            document.set_font_policy(policy);
        }
    }

    pub fn font_policy(&self) -> &FontMatchPolicy {
        &self.font_policy
    }

    pub fn set_fallback_font(&mut self, bytes: Vec<u8>) -> Result<(), ReaderError> {
        self.set_fallback_font_shared(Arc::from(bytes))
    }

    /// 设置最终兜底字体（共享字节）。
    pub fn set_fallback_font_shared(&mut self, bytes: Arc<[u8]>) -> Result<(), ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.set_fallback_font_shared(bytes);
        Ok(())
    }

    pub fn clear_fallback_font(&mut self) {
        if let Some(document) = self.document.as_mut() {
            document.clear_fallback_font();
        }
    }

    /// 设置渲染 DPI。
    pub fn set_thumbnail_options(&mut self, options: ThumbnailOptions) {
        self.thumbnail_options = options;
    }

    pub fn thumbnail_options(&self) -> ThumbnailOptions {
        self.thumbnail_options
    }

    pub fn set_dpi(&mut self, dpi: f64) {
        self.dpi = dpi;
    }

    /// 当前渲染 DPI。
    pub fn dpi(&self) -> f64 {
        self.dpi
    }
}

#[cfg(test)]
mod tests {
    use super::{FontMatchPolicy, SharedFontProvider};
    use ofdbox_folio::ir::{FontProvider, FontRequest, Size};
    use std::collections::HashMap;
    use std::sync::Arc;

    #[test]
    fn provider_matches_alias_and_falls_back() {
        let provider = SharedFontProvider::new();
        let mut fonts = HashMap::new();
        fonts.insert(
            FontMatchPolicy::normalize("SimSun"),
            Arc::<[u8]>::from(&b"font"[..]),
        );
        provider.set_fonts(fonts);
        let mut provider = provider;

        let request = FontRequest {
            family_name: Some("宋体"),
            ..FontRequest::default()
        };
        assert!(provider.load(&request).expect("alias").is_some());

        // 关闭系统字体解析：否则未知字体族会被系统里的通用 CJK 字体接住，
        // 这里要单独验证「注入字体 → 系统字体 → 兜底」的最后一级。
        if let Ok(mut state) = provider.state.lock() {
            state.system = None;
        }
        provider.set_fallback(Some(Arc::from(&b"fallback"[..])));
        let request = FontRequest {
            family_name: Some("UnknownFont"),
            ..FontRequest::default()
        };
        assert_eq!(
            provider.load(&request).expect("fallback").as_deref(),
            Some(&b"fallback"[..])
        );
    }

    #[test]
    fn reports_broken_mask_as_render_diagnostic() {
        use ofdbox_folio::ir::{
            DiagnosticCode, Element, FixedDocument, Group, ImageAsset, ImageElement, ImageFormat,
            Matrix, Page, PageInfo, Rect, ResourceStore, Rotation, Scene,
        };

        // 1×1 的 PNG 图片，配一份无法解码的 JBIG2 蒙版。
        let mut png_bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png_bytes, 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("png header");
            writer
                .write_image_data(&[200, 30, 30, 255])
                .expect("png data");
        }

        let mut store = ResourceStore::new();
        let mask_id = store.add_image(ImageAsset::new(
            ImageFormat::Jbig2,
            Arc::from(&b"not-a-jbig2"[..]),
            1,
            1,
        ));
        let mask = store.image(mask_id).cloned().expect("mask");
        let image_id = store.add_image(
            ImageAsset::new(ImageFormat::Png, Arc::from(png_bytes), 1, 1).with_mask(mask),
        );
        let image = store.image(image_id).cloned().expect("image");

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
                root: Group {
                    children: vec![Element::Image(ImageElement {
                        image,
                        rect: Rect::new(10.0, 10.0, 20.0, 20.0),
                        transform: Matrix::IDENTITY,
                        alpha: 1.0,
                    })],
                    ..Group::default()
                },
                diagnostics: Vec::new(),
            },
        ));
        let bytes = ofdbox_folio::ofd::write_fixed(
            &document,
            &ofdbox_folio::ofd::OfdWriteOptions::default(),
        )
        .expect("ofd");

        let mut reader = super::ReaderDocument::open_bytes(bytes).expect("open ofd");
        let rendered = reader.render_page(0, 96.0).expect("render");
        assert_eq!(
            rendered.diagnostics.len(),
            1,
            "诊断: {:?}",
            rendered.diagnostics
        );
        assert_eq!(rendered.diagnostics[0].code, DiagnosticCode::Image);
        assert!(rendered.png.starts_with(b"\x89PNG"));
    }

    #[test]
    fn exposes_document_outline() {
        use ofdbox_folio::ir::{
            Destination, FixedDocument, Group, Page, PageInfo, Point, Rect, Rotation, Scene, Size,
        };

        let page = || {
            Page::new(
                PageInfo {
                    media_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                    crop_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                    rotation: Rotation::None,
                    label: None,
                },
                Scene {
                    size: Size::new(100.0, 80.0),
                    root: Group::default(),
                    diagnostics: Vec::new(),
                },
            )
        };
        let mut document = FixedDocument::default();
        document.pages.push(page());
        document.pages.push(page());
        document.outline.push(super::OutlineItem {
            title: "第一节".to_owned(),
            destination: Destination {
                page: 1,
                point: Point::new(0.0, 0.0),
            },
            children: Vec::new(),
        });
        let bytes = ofdbox_folio::ofd::write_fixed(
            &document,
            &ofdbox_folio::ofd::OfdWriteOptions::default(),
        )
        .expect("ofd");

        let reader = super::ReaderDocument::open_bytes(bytes).expect("open ofd");
        assert_eq!(reader.outline().len(), 1);
        assert_eq!(reader.outline()[0].title, "第一节");
        assert_eq!(reader.outline()[0].destination.page, 1);
    }

    #[test]
    fn opens_pdf_content() {
        use ofdbox_folio::ir::{FixedDocument, Page, PageInfo, Rect, Rotation, Scene};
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
        let bytes =
            ofdbox_folio::pdf::write_fixed(&document, &ofdbox_folio::pdf::PdfOptions::default())
                .expect("pdf");
        let mut reader = super::ReaderDocument::open_bytes(bytes).expect("open pdf");
        assert_eq!(reader.page_count(), 1);
        let rendered = reader.render_page(0, 96.0).expect("render");
        assert!(rendered.png.starts_with(b"\x89PNG"));
    }

    #[cfg(windows)]
    #[test]
    fn selects_text_by_drag() {
        use ofdbox_folio::ir::{
            Cluster, Element, FixedDocument, FontAsset, Glyph, GlyphRun, Group, Matrix, Page,
            PageInfo, Paint, Rect, Rgba, Rotation, Scene, TextElement,
        };
        use std::sync::Arc;

        let Ok(bytes) = std::fs::read("C:/Windows/Fonts/arial.ttf") else {
            return;
        };
        let Ok(face) = ttf_parser::Face::parse(&bytes, 0) else {
            return;
        };
        let Some(id) = face.glyph_index('A') else {
            return;
        };
        let font = Arc::new(FontAsset::new(Arc::from(bytes), 0).with_family("Arial"));
        let run = Arc::new(GlyphRun::new(
            "AA".to_owned(),
            vec![
                Glyph {
                    id: u32::from(id.0),
                    x: 0.0,
                    y: 0.0,
                    advance: 8.0,
                },
                Glyph {
                    id: u32::from(id.0),
                    x: 8.0,
                    y: 0.0,
                    advance: 8.0,
                },
            ],
            vec![
                Cluster {
                    text_start: 0,
                    text_end: 1,
                    glyph_start: 0,
                    glyph_end: 1,
                },
                Cluster {
                    text_start: 1,
                    text_end: 2,
                    glyph_start: 1,
                    glyph_end: 2,
                },
            ],
        ));
        let mut scene = Scene {
            size: Size::new(100.0, 80.0),
            ..Scene::default()
        };
        scene.root = Group {
            children: vec![Element::Text(TextElement {
                font,
                font_size: 10.0,
                transform: Matrix::IDENTITY,
                run,
                fill: Some(Paint::Color(Rgba::BLACK)),
                stroke: None,
            })],
            ..Group::default()
        };
        let mut document = FixedDocument::default();
        document.pages.push(Page::new(
            PageInfo {
                media_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                crop_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                rotation: Rotation::None,
                label: None,
            },
            scene,
        ));
        let bytes =
            ofdbox_folio::pdf::write_fixed(&document, &ofdbox_folio::pdf::PdfOptions::default())
                .expect("pdf");
        let mut reader = super::ReaderDocument::open_bytes(bytes).expect("open pdf");

        // 两个字形都从页面左上角开始，10 号字高约 2.5 毫米。
        let start = reader
            .hit_test(0, 1.0, 1.5)
            .expect("hit")
            .expect("第一个字形");
        assert_eq!(start.char_offset, 0);
        let end = reader
            .hit_test(0, 10.0, 1.5)
            .expect("hit")
            .expect("第二个字形");
        assert!(end.item >= 1, "end = {end:?}");

        let text = reader.selection_text_between(start, end).expect("text");
        assert!(text.contains('A'), "text = {text:?}");
        let rects = reader.selection_rects_between(start, end).expect("rects");
        assert!(!rects.is_empty());
        assert_eq!(rects[0].0, 0);
        assert!(!rects[0].1.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn searches_pdf_text() {
        use ofdbox_folio::ir::{
            Cluster, Element, FixedDocument, FontAsset, Glyph, GlyphRun, Group, Matrix, Page,
            PageInfo, Paint, Rect, Rgba, Rotation, Scene, TextElement,
        };
        use std::sync::Arc;

        let Ok(bytes) = std::fs::read("C:/Windows/Fonts/arial.ttf") else {
            return;
        };
        let Ok(face) = ttf_parser::Face::parse(&bytes, 0) else {
            return;
        };
        let Some(glyph) = face.glyph_index('A') else {
            return;
        };
        let font = Arc::new(FontAsset::new(Arc::from(bytes), 0).with_family("Arial"));
        let run = Arc::new(GlyphRun::new(
            "A".to_owned(),
            vec![Glyph {
                id: u32::from(glyph.0),
                x: 0.0,
                y: 0.0,
                advance: 8.0,
            }],
            vec![Cluster {
                text_start: 0,
                text_end: 1,
                glyph_start: 0,
                glyph_end: 1,
            }],
        ));
        let mut scene = Scene {
            size: Size::new(100.0, 80.0),
            ..Scene::default()
        };
        scene.root = Group {
            children: vec![Element::Text(TextElement {
                font,
                font_size: 10.0,
                transform: Matrix::IDENTITY,
                run,
                fill: Some(Paint::Color(Rgba::BLACK)),
                stroke: None,
            })],
            ..Group::default()
        };
        let mut document = FixedDocument::default();
        document.pages.push(Page::new(
            PageInfo {
                media_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                crop_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                rotation: Rotation::None,
                label: None,
            },
            scene,
        ));
        let pdf =
            ofdbox_folio::pdf::write_fixed(&document, &ofdbox_folio::pdf::PdfOptions::default())
                .expect("pdf");
        let mut reader = super::ReaderDocument::open_bytes(pdf).expect("open pdf");
        assert_eq!(reader.page_text(0).expect("text").trim(), "A");
        assert_eq!(reader.search("A").expect("search").len(), 1);
    }
}
