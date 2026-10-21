//! 文档会话：打开 OFD、维护当前页，并按需渲染为位图。
//!
//! 本 crate 不依赖任何 UI 框架，桌面端、移动端和以后的 Web 端共用。

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use ofdbox_core::{OfdPackage, PageView};
use ofdbox_reader_render::{PageError, RenderedPage, render_scene};
use ofdbox_render::{
    DiagnosticCode, FontRequest, OfdFrontend, PoolBudget, RenderOptions, ResourcePool, Scene, Size,
};
use thiserror::Error;

/// 阅读器错误。
#[derive(Debug, Error)]
pub enum ReaderError {
    /// OFD 包解析失败。
    #[error("OFD 解析失败: {0}")]
    Ofd(#[from] ofdbox_core::OfdError),
    /// 场景构建失败。
    #[error("场景构建失败: {0}")]
    Render(#[from] ofdbox_render::RenderError),
    /// 页面光栅化失败。
    #[error("页面渲染失败: {0}")]
    Page(#[from] PageError),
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

/// 已打开的 OFD 文档。
pub struct ReaderDocument {
    package: OfdPackage,
    pages: Vec<PageView>,
    pool: ResourcePool,
    options: RenderOptions,
    local_fonts: Arc<HashMap<String, Arc<[u8]>>>,
    missing_fonts: bool,
}

impl ReaderDocument {
    /// 从内存中的 OFD 字节打开文档。
    pub fn open_bytes(bytes: Vec<u8>, options: RenderOptions) -> Result<Self, ReaderError> {
        let mut package = OfdPackage::from_bytes(bytes)?;
        let document = package.parse_document()?;
        let pages: Vec<PageView> = document
            .pages()
            .map(|pages| pages.pages().collect())
            .unwrap_or_default();

        if pages.is_empty() {
            return Err(ReaderError::EmptyDocument);
        }

        Ok(Self {
            package,
            pages,
            pool: ResourcePool::new(PoolBudget::default()),
            options,
            local_fonts: Arc::new(HashMap::new()),
            missing_fonts: false,
        })
    }

    /// 收集文档声明的字体名称，供 Web 端查询本机字体。
    pub fn font_names(&mut self) -> Result<Vec<String>, ReaderError> {
        let document = self.package.parse_document()?;
        let mut locations = Vec::new();
        if let Some(common) = document.common_data() {
            locations.extend(common.public_res().map(str::to_owned));
            locations.extend(common.document_res().map(str::to_owned));
        }

        let mut names = BTreeSet::new();
        for location in locations {
            let resources = self.package.parse_res_from_document(&location)?;
            for font in resources.fonts() {
                for name in [font.font_name(), font.family_name()].into_iter().flatten() {
                    let name = name.trim();
                    if !name.is_empty() {
                        names.insert(name.to_owned());
                    }
                }
            }
        }

        Ok(names.into_iter().collect())
    }

    /// 注入本机字体。`names` 用换行分隔 family/fullName/postscriptName。
    pub fn set_local_fonts(&mut self, fonts: Vec<(String, Vec<u8>)>) {
        let mut map = HashMap::new();

        for (names, bytes) in fonts {
            let bytes: Arc<[u8]> = Arc::from(bytes);

            for name in names
                .split('\n')
                .map(str::trim)
                .filter(|name| !name.is_empty())
            {
                let key = normalize_font_key(name);
                if !key.is_empty() {
                    map.insert(key, Arc::clone(&bytes));
                }
            }
        }

        self.local_fonts = Arc::new(map);
    }

    /// 页面数量。
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// 渲染指定页。
    pub fn render_page(&mut self, index: usize, dpi: f64) -> Result<RenderedPage, ReaderError> {
        let (scene, mut options) = self.build_scene(index)?;
        options.dpi = dpi;
        Ok(render_scene(&scene, &options)?)
    }

    /// 渲染指定页为缩略图，按页面尺寸计算 DPI，使长边不超过 `max_dimension`。
    pub fn render_thumbnail(
        &mut self,
        index: usize,
        thumbnail: ThumbnailOptions,
    ) -> Result<RenderedPage, ReaderError> {
        let (scene, mut options) = self.build_scene(index)?;
        options.dpi = thumbnail_dpi(scene.size, thumbnail);
        Ok(render_scene(&scene, &options)?)
    }

    fn build_scene(&mut self, index: usize) -> Result<(Scene, RenderOptions), ReaderError> {
        let page = self
            .pages
            .get(index)
            .cloned()
            .ok_or(ReaderError::PageOutOfRange(index))?;

        let options = self.options.clone();
        let local_fonts = Arc::clone(&self.local_fonts);
        let mut frontend = OfdFrontend::new(&mut self.package, &self.pool, options.clone())
            .with_font_resolver(move |request| Ok(lookup_local_font(&local_fonts, request)));
        let scene = frontend.build_page(&page)?;
        drop(frontend);

        self.missing_fonts = scene
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::Font);

        Ok((scene, options))
    }

    /// 最近一次构建页面时是否缺少字体。
    pub fn has_missing_fonts(&self) -> bool {
        self.missing_fonts
    }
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

fn normalize_font_key(name: &str) -> String {
    name.chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-' && *ch != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

fn font_aliases(key: &str) -> &'static [&'static str] {
    match key {
        "simsun" | "宋体" | "新宋体" | "nsimsun" => &["simsun", "宋体", "新宋体", "nsimsun"],
        "microsoftyahei" | "微软雅黑" | "msyh" => &["microsoftyahei", "微软雅黑", "msyh"],
        "simhei" | "黑体" => &["simhei", "黑体"],
        "kaiti" | "楷体" | "楷体gb2312" => &["kaiti", "楷体", "楷体gb2312"],
        "fangsong" | "仿宋" | "仿宋gb2312" => &["fangsong", "仿宋", "仿宋gb2312"],
        "dengxian" | "等线" => &["dengxian", "等线"],
        _ => &[],
    }
}

fn lookup_local_font(
    fonts: &HashMap<String, Arc<[u8]>>,
    request: &FontRequest<'_>,
) -> Option<Arc<[u8]>> {
    let mut candidates = Vec::new();

    for name in [request.family_name, request.font_name]
        .into_iter()
        .flatten()
    {
        candidates.push(normalize_font_key(name));
    }

    if let Some(file) = request.font_file {
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        candidates.push(normalize_font_key(stem));
    }

    for key in candidates.into_iter().filter(|key| !key.is_empty()) {
        if let Some(bytes) = fonts.get(&key) {
            return Some(Arc::clone(bytes));
        }

        for alias in font_aliases(&key) {
            if let Some(bytes) = fonts.get(*alias) {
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
}

impl Default for ReaderSession {
    fn default() -> Self {
        Self {
            document: None,
            current: 0,
            dpi: 144.0,
            thumbnail_options: ThumbnailOptions::default(),
        }
    }
}

impl ReaderSession {
    /// 打开文档，返回页数。
    pub fn open_bytes(&mut self, bytes: Vec<u8>) -> Result<usize, ReaderError> {
        let options = RenderOptions {
            dpi: self.dpi,
            ..RenderOptions::default()
        };
        let document = ReaderDocument::open_bytes(bytes, options)?;
        let count = document.page_count();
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
