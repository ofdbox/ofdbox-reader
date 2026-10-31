use std::sync::Arc;

use dioxus::prelude::*;
use ofdbox_reader_core::{
    AttachmentId, AttachmentInfo, FontMatchPolicy, OutlineItem, ReaderSession, Rect, SearchHitInfo,
    TextPosition, ThumbnailOptions,
};

/// 阅读器状态与操作入口。
#[derive(Clone, Copy, PartialEq)]
pub struct ReaderHandle {
    session: Signal<Option<ReaderSession>>,
    /// 当前页的 PNG data URL。
    pub page_url: Signal<Option<String>>,
    /// 最近一次错误。
    pub error: Signal<Option<String>>,
    /// 是否正在渲染。
    pub loading: Signal<bool>,
    /// 阻塞式加载提示（例如「正在加载字体…」）；`Some` 时页面区只显示提示，
    /// 不渲染 tile/缩略图，避免先显示缺字或半成品。
    pub loading_message: Signal<Option<String>>,
    /// 总页数。
    pub page_count: Signal<usize>,
    /// 当前页索引（从 0 开始）。
    pub current_page: Signal<usize>,
    /// 当前文件名。
    pub file_name: Signal<Option<String>>,
    /// 等待密码的文档（文件名、字节）。
    pub password_pending: Signal<Option<(String, Vec<u8>)>>,
    /// 密码错误提示。
    pub password_error: Signal<Option<String>>,
    /// 每页缩略图（PNG data URL）。
    pub thumbnails: Signal<Vec<Option<String>>>,
    /// 搜索输入。
    pub search_query: Signal<String>,
    /// 跨页搜索结果。
    pub search_results: Signal<Vec<SearchHitInfo>>,
    /// 搜索错误。
    pub search_error: Signal<Option<String>>,
    /// 选择起始页（UI 为 1 基）。
    pub selection_start_page: Signal<String>,
    /// 选择起始字符偏移。
    pub selection_start_char: Signal<String>,
    /// 选择结束页（UI 为 1 基）。
    pub selection_end_page: Signal<String>,
    /// 选择结束字符偏移。
    pub selection_end_char: Signal<String>,
    /// 跨页选择结果。
    pub selection_result: Signal<Option<String>>,
    /// 选择错误。
    pub selection_error: Signal<Option<String>>,
    /// 当前页渲染诊断（图片跳过、蒙版降级等），不影响页面显示。
    pub render_diagnostics: Signal<Vec<String>>,
    /// 文档大纲，打开文档后填充。
    pub outline: Signal<Vec<OutlineItem>>,
    /// 文档附件，打开文档后填充。
    pub attachments: Signal<Vec<AttachmentInfo>>,
    /// 当前页尺寸（毫米）。
    pub page_size: Signal<(f64, f64)>,
    /// 当前页选择高亮矩形（毫米）。
    pub selection_rects: Signal<Vec<Rect>>,
    /// 最近一次拖拽选中的文本。
    pub selected_text: Signal<Option<String>>,
    /// 页面缩放倍率（在阅读模式的基准比例之上，1.0 = 正好适应）。
    pub zoom: Signal<f64>,
    /// 阅读模式（缩放基准）。
    pub mode: Signal<DisplayMode>,
    /// 页面区的可用尺寸（CSS px，已去掉内边距）。
    pub stage_size: Signal<(f64, f64)>,
    /// 是否处于连续滚动视图。
    pub continuous: Signal<bool>,
    /// 连续视图的每页 data URL（按页缓存）。
    pub page_urls: Signal<Vec<Option<String>>>,
    /// 每页尺寸（毫米），打开文档时一次性取到，用于连续视图占位。
    pub page_sizes: Signal<Vec<(f64, f64)>>,
    /// tile URL 前缀；`Some` 时页面由显示核心按 tile 渲染，`None` 时走整页 data URL。
    ///
    /// 只有桌面端能提供 `ofdbox://` 自定义协议，Web/移动端保持整页渲染。
    pub tile_base: Signal<Option<String>>,
    /// tile 内容代数，必须与桌面 tile 服务的 generation 一致，否则请求会 404。
    pub tile_generation: Signal<u64>,
    /// Web 端是否启用 blob tile 渲染（wasm 侧光栅化 + `URL.createObjectURL`）。
    pub web_tiles: Signal<bool>,
    /// blob tile 版本号：有新图就绪或内容失效时递增，用来触发重绘。
    pub tile_blob_epoch: Signal<u64>,
    thumbnail_epoch: Signal<u64>,
    /// 待生成的缩略图队列（按离可视区域的距离排序，屏幕上的在前）。
    thumbnail_queue: Signal<Vec<usize>>,
    /// 当前缩略图可视区域的中心页，用于优先级排序和缓存淘汰。
    thumbnail_anchor: Signal<usize>,
    /// 缩略图后台任务是否在跑（同一时间只跑一个）。
    thumbnail_running: Signal<bool>,
    generate_thumbnails: bool,
    thumbnail_options: ThumbnailOptions,
    font_policy: Signal<FontMatchPolicy>,
}

/// 1 毫米在 96 dpi 下的 CSS 像素数。
pub const PX_PER_MM: f64 = 96.0 / 25.4;

/// 自适应类模式预留的像素余量。
///
/// 浏览器的 `scrollHeight` 按整数向上取整、`clientHeight` 按整数四舍五入，页面
/// 正好等于可用区域时会因为亚像素误差冒出一条滚动条；留 2px 余量避免「自适应
/// 高度却出现滚动条」（视觉上不可见）。
pub const FIT_SLACK: f64 = 2.0;

/// 打开文档时先渲染的缩略图数量（以当前页为中心，首屏侧栏够用即可）。
const THUMBNAIL_INITIAL: usize = 12;
/// 缩略图缓存上限：超过后淘汰离当前可视区域最远的。
const THUMBNAIL_CACHE_LIMIT: usize = 60;
/// 可见范围外额外预取的页数。
const THUMBNAIL_MARGIN: usize = 3;
/// 缩略图队列上限：快速拖动时只保留离可视区域最近的这么多页。
const THUMBNAIL_QUEUE_LIMIT: usize = 48;

/// 缩放倍率限制在 10%–800%。
pub fn clamp_zoom(zoom: f64) -> f64 {
    if zoom.is_finite() {
        zoom.clamp(0.1, 8.0)
    } else {
        1.0
    }
}

/// 显示模式：决定缩放倍率怎么算（倍率 1.0 = 实际大小）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DisplayMode {
    /// 实际大小：100%，1 毫米按 96 dpi 换算成 CSS 像素。
    ActualSize,
    /// 自适应宽度：按文档**最宽**的页铺满可用宽度。
    FitWidth,
    /// 自适应高度：按文档**最高**的页铺满可用高度。
    FitHeight,
    /// 自适应页面：按**当前页**整页可见（宽高取较小者）。
    FitPage,
    /// 手动缩放（用户点过缩放按钮后，模式不再选中）。
    #[default]
    Custom,
}

impl DisplayMode {
    /// 界面上的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::ActualSize => "实际大小",
            Self::FitWidth => "自适应宽度",
            Self::FitHeight => "自适应高度",
            Self::FitPage => "自适应页面",
            Self::Custom => "自定义",
        }
    }

    /// 是否是「自动算倍率」的模式。
    pub fn is_fit(self) -> bool {
        matches!(self, Self::FitWidth | Self::FitHeight | Self::FitPage)
    }
}

/// 页面在实际大小（100%）下的 CSS 像素尺寸。
pub fn actual_size(page_mm: (f64, f64)) -> (f64, f64) {
    (
        page_mm.0.max(0.1) * PX_PER_MM,
        page_mm.1.max(0.1) * PX_PER_MM,
    )
}

/// 计算某个显示模式对应的缩放倍率；`Custom` 时原样返回 `current_zoom`。
///
/// - 自适应宽度/高度用**整篇文档**的最大页面尺寸，保证任何一页都不会溢出；
/// - 自适应页面用**当前页**，整页可见。
pub fn zoom_for_mode(
    mode: DisplayMode,
    stage: (f64, f64),
    pages: &[(f64, f64)],
    current: usize,
    current_zoom: f64,
) -> f64 {
    let (stage_width, stage_height) = (stage.0.max(1.0), stage.1.max(1.0));
    // 自适应类模式留出 FIT_SLACK，避免亚像素误差顶出滚动条。
    let fit_width = (stage_width - FIT_SLACK).max(1.0);
    let fit_height = (stage_height - FIT_SLACK).max(1.0);
    let pages: Vec<(f64, f64)> = pages
        .iter()
        .copied()
        .filter(|(width, height)| *width > 0.0 && *height > 0.0)
        .collect();
    let widest = pages
        .iter()
        .map(|(width, _)| *width)
        .fold(0.0_f64, f64::max);
    let tallest = pages
        .iter()
        .map(|(_, height)| *height)
        .fold(0.0_f64, f64::max);
    let current_page = pages
        .get(current)
        .copied()
        .or_else(|| pages.first().copied())
        .unwrap_or((210.0, 297.0));
    match mode {
        DisplayMode::ActualSize => 1.0,
        DisplayMode::FitWidth if widest > 0.0 => fit_width / (widest * PX_PER_MM),
        DisplayMode::FitHeight if tallest > 0.0 => fit_height / (tallest * PX_PER_MM),
        DisplayMode::FitPage => {
            let (width, height) = actual_size(current_page);
            (fit_width / width).min(fit_height / height)
        }
        _ => current_zoom,
    }
}

/// 计算页面在屏幕上的显示尺寸（CSS px）。
///
/// 结果取整到整像素：亚像素尺寸会被浏览器按整数向上取整，正好贴边时顶出一条
/// 多余的滚动条。
pub fn page_display_size(zoom: f64, page_mm: (f64, f64)) -> (f64, f64) {
    let (width, height) = actual_size(page_mm);
    let zoom = clamp_zoom(zoom);
    (
        (width * zoom).floor().max(1.0),
        (height * zoom).floor().max(1.0),
    )
}

/// 在组件中创建阅读器状态（桌面/Web 默认生成缩略图）。
pub fn use_reader() -> ReaderHandle {
    use_reader_with_thumbnails(true)
}

/// 在组件中创建阅读器状态，可关闭缩略图生成（例如手机端）。
pub fn use_reader_with_thumbnails(generate_thumbnails: bool) -> ReaderHandle {
    ReaderHandle {
        session: use_signal(|| None::<ReaderSession>),
        page_url: use_signal(|| None::<String>),
        error: use_signal(|| None::<String>),
        loading: use_signal(|| false),
        loading_message: use_signal(|| None::<String>),
        page_count: use_signal(|| 0usize),
        current_page: use_signal(|| 0usize),
        file_name: use_signal(|| None::<String>),
        password_pending: use_signal(|| None::<(String, Vec<u8>)>),
        password_error: use_signal(|| None::<String>),
        thumbnails: use_signal(Vec::new),
        search_query: use_signal(String::new),
        search_results: use_signal(Vec::new),
        search_error: use_signal(|| None::<String>),
        selection_start_page: use_signal(|| "1".to_owned()),
        selection_start_char: use_signal(|| "0".to_owned()),
        selection_end_page: use_signal(|| "2".to_owned()),
        selection_end_char: use_signal(|| "5".to_owned()),
        selection_result: use_signal(|| None::<String>),
        selection_error: use_signal(|| None::<String>),
        render_diagnostics: use_signal(Vec::new),
        outline: use_signal(Vec::new),
        attachments: use_signal(Vec::new),
        page_size: use_signal(|| (0.0, 0.0)),
        selection_rects: use_signal(Vec::new),
        selected_text: use_signal(|| None::<String>),
        zoom: use_signal(|| 1.0_f64),
        mode: use_signal(|| DisplayMode::FitWidth),
        stage_size: use_signal(|| (0.0_f64, 0.0_f64)),
        continuous: use_signal(|| false),
        page_urls: use_signal(Vec::new),
        page_sizes: use_signal(Vec::new),
        tile_base: use_signal(|| None::<String>),
        tile_generation: use_signal(|| 0u64),
        web_tiles: use_signal(|| false),
        tile_blob_epoch: use_signal(|| 0u64),
        thumbnail_epoch: use_signal(|| 0u64),
        thumbnail_queue: use_signal(Vec::new),
        thumbnail_anchor: use_signal(|| 0usize),
        thumbnail_running: use_signal(|| false),
        generate_thumbnails,
        thumbnail_options: ThumbnailOptions::default(),
        font_policy: use_signal(FontMatchPolicy::default),
    }
}

impl ReaderHandle {
    /// 打开内存中的文档。
    pub fn open_bytes(&mut self, name: String, bytes: Vec<u8>) {
        self.open_with_password(name, bytes, None);
    }

    /// 用密码打开内存中的文档；密码错误时保留待打开的字节。
    pub fn open_with_password(&mut self, name: String, bytes: Vec<u8>, password: Option<String>) {
        self.open_with_password_fonts(name, bytes, password, None);
    }

    /// 打开文档并可在打开前注入字体。
    ///
    /// DOCX 在打开时就要排版，Web 端必须先拿到本机字体再打开，否则排版结果是缺字形的。
    pub fn open_with_password_fonts(
        &mut self,
        name: String,
        bytes: Vec<u8>,
        password: Option<String>,
        fonts: Option<(
            Vec<(String, std::sync::Arc<[u8]>)>,
            Option<std::sync::Arc<[u8]>>,
        )>,
    ) {
        self.loading.set(true);
        self.error.set(None);
        self.search_results.set(Vec::new());
        self.search_error.set(None);
        self.selection_result.set(None);
        self.selection_error.set(None);
        self.render_diagnostics.set(Vec::new());
        self.outline.set(Vec::new());
        self.attachments.set(Vec::new());
        self.selection_rects.set(Vec::new());
        self.selected_text.set(None);

        let mut session = ReaderSession::default();
        session.set_thumbnail_options(self.thumbnail_options);
        session.set_font_policy((self.font_policy)());
        let result = match fonts {
            Some((fonts, fallback)) => {
                session.open_bytes_with_fonts(bytes.clone(), password.as_deref(), fonts, fallback)
            }
            None => session.open_bytes_with_password(bytes.clone(), password.as_deref()),
        };

        match result {
            Ok(count) => {
                self.outline.set(session.outline().to_vec());
                self.attachments.set(session.attachments().to_vec());
                // 一次性取到每页尺寸，连续视图用它给未渲染的页占位。
                let sizes: Vec<(f64, f64)> = (0..count)
                    .map(|index| session.page_size(index).unwrap_or((0.0, 0.0)))
                    .collect();
                *self.session.write() = Some(session);
                self.page_count.set(count);
                self.page_sizes.set(sizes);
                self.current_page.set(0);
                self.file_name.set(Some(name));
                self.password_pending.set(None);
                self.password_error.set(None);
                self.page_urls.set(vec![None; count]);
                self.refresh();
                // 自适应类模式按新文档的页面尺寸重新算倍率。
                if (self.mode)().is_fit() {
                    self.set_mode((self.mode)());
                }
                if (self.continuous)() {
                    self.render_pages(0, 1);
                }
                self.scroll_to_top();
                self.restart_thumbnails();
            }
            Err(error) if error.is_password_required() || error.is_password_incorrect() => {
                let message = error
                    .is_password_incorrect()
                    .then(|| "密码不正确，请重试".to_owned());
                self.password_pending.set(Some((name, bytes)));
                self.password_error.set(message);
                self.loading.set(false);
            }
            Err(error) => {
                self.error.set(Some(format!("无法打开文档：{error}")));
                self.loading.set(false);
            }
        }
    }

    /// 提交密码继续打开。
    pub fn submit_password(&mut self, password: String) {
        if let Some((name, bytes)) = (self.password_pending)().clone() {
            self.open_with_password(name, bytes, Some(password));
        }
    }

    /// 取消密码输入。
    pub fn cancel_password(&mut self) {
        self.password_pending.set(None);
        self.password_error.set(None);
    }

    /// 字体晚到后重新打开文档（DOCX 排版需要重来一次），尽量保留阅读位置。
    pub fn reopen_with_fonts(
        &mut self,
        name: String,
        bytes: Vec<u8>,
        fonts: Vec<(String, std::sync::Arc<[u8]>)>,
        fallback: Option<std::sync::Arc<[u8]>>,
    ) {
        let page = (self.current_page)();
        let zoom = (self.zoom)();
        let mode = (self.mode)();
        let continuous = (self.continuous)();
        self.open_with_password_fonts(name, bytes, None, Some((fonts, fallback)));
        let count = (self.page_count)();
        if count == 0 {
            return;
        }
        self.current_page.set(page.min(count - 1));
        self.zoom.set(zoom);
        self.mode.set(mode);
        self.continuous.set(continuous);
        self.refresh();
        self.restart_thumbnails();
    }

    /// 启用/关闭 tile 渲染。`base` 是 tile URL 前缀，由平台决定。
    pub fn set_tile_base(&mut self, base: Option<String>) {
        self.tile_base.set(base);
    }

    /// 同步 tile 内容代数（打开文档、注入字体后由桌面端调用）。
    pub fn set_tile_generation(&mut self, generation: u64) {
        self.tile_generation.set(generation);
    }

    /// 当前是否由显示核心按 tile 渲染（桌面自定义协议，或 Web 端 blob tile）。
    pub fn tiles_enabled(&self) -> bool {
        (self.tile_base)().is_some() || (self.web_tiles)()
    }

    /// 启用/关闭 Web 端 blob tile 渲染。
    pub fn set_web_tiles(&mut self, enabled: bool) {
        self.web_tiles.set(enabled);
    }

    /// Web 端 blob tile 是否启用。
    pub fn web_tiles_enabled(&self) -> bool {
        (self.web_tiles)()
    }

    /// 通知有新的 blob tile 就绪（或内容失效），触发一次重绘。
    pub fn bump_tile_blobs(&mut self) {
        let epoch = (self.tile_blob_epoch)().wrapping_add(1);
        self.tile_blob_epoch.set(epoch);
    }

    /// 设置阻塞式加载提示；`Some` 时页面区只显示提示，不渲染内容。
    pub fn set_loading_message(&mut self, message: Option<String>) {
        self.loading_message.set(message);
    }

    /// 结束阻塞式加载：清掉提示，开始渲染页面和缩略图。
    pub fn finish_loading(&mut self) {
        self.set_loading_message(None);
        self.refresh();
        self.restart_thumbnails();
    }

    /// 重新渲染当前页。
    pub fn refresh(&mut self) {
        self.loading.set(true);
        // 换页或换文档后旧的选中状态失效。
        self.selection_rects.set(Vec::new());
        self.selected_text.set(None);

        // tile 模式：页面由显示核心按可视区域逐块光栅化，这里不再整页渲染，
        // 否则每次翻页都会多渲染一张没人看的整页图。
        if self.tiles_enabled() {
            self.page_url.set(None);
            self.render_diagnostics.set(Vec::new());
            self.error.set(None);
            let size = self.current_page_size();
            self.page_size.set(size);
            self.loading.set(false);
            return;
        }

        let result = {
            let mut session = self.session.write();
            session.as_mut().map(ReaderSession::render_current)
        };

        match result {
            Some(Ok(page)) => {
                self.render_diagnostics.set(
                    page.diagnostics
                        .iter()
                        .map(|diagnostic| diagnostic.message.clone())
                        .collect(),
                );
                self.page_url.set(Some(page.data_url()));
                self.error.set(None);
            }
            Some(Err(error)) => {
                self.render_diagnostics.set(Vec::new());
                self.page_url.set(None);
                self.error.set(Some(format!("这一页渲染失败：{error}")));
            }
            None => {
                self.render_diagnostics.set(Vec::new());
                self.page_url.set(None);
                self.error.set(Some("尚未打开文档".to_owned()));
            }
        }

        // 连续视图开着时，换页/换文档后要重建缓存。
        if (self.continuous)() {
            self.render_pages(
                (self.current_page)().saturating_sub(1),
                (self.current_page)() + 1,
            );
        }
        let size = self.current_page_size();
        self.page_size.set(size);
        self.loading.set(false);
    }

    /// 当前页尺寸（毫米）；取不到时返回 (0, 0)。
    fn current_page_size(&mut self) -> (f64, f64) {
        let index = (self.current_page)();
        let mut session = self.session.write();
        session
            .as_mut()
            .and_then(|session| session.page_size(index).ok())
            .unwrap_or((0.0, 0.0))
    }

    /// 在当前页做命中测试；坐标单位毫米，原点左上。
    pub fn hit_test(
        &mut self,
        page: usize,
        x: f64,
        y: f64,
    ) -> Result<Option<TextPosition>, String> {
        let mut session = self.session.write();
        session
            .as_mut()
            .ok_or_else(|| "尚未打开文档".to_owned())?
            .hit_test(page, x, y)
            .map_err(|error| error.to_string())
    }

    /// 按锚点与焦点取选择文本。
    pub fn selection_text_between(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<String, String> {
        let mut session = self.session.write();
        session
            .as_mut()
            .ok_or_else(|| "尚未打开文档".to_owned())?
            .selection_text_between(anchor, focus)
            .map_err(|error| error.to_string())
    }

    /// 按锚点与焦点取页面矩形。
    pub fn selection_rects_between(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<Vec<(usize, Vec<Rect>)>, String> {
        let mut session = self.session.write();
        session
            .as_mut()
            .ok_or_else(|| "尚未打开文档".to_owned())?
            .selection_rects_between(anchor, focus)
            .map_err(|error| error.to_string())
    }

    /// 跳到指定页。
    pub fn go_to(&mut self, index: usize) {
        let changed = {
            let mut session = self.session.write();
            session
                .as_mut()
                .is_some_and(|session| session.set_page(index).is_ok())
        };

        if changed {
            self.current_page.set(index);
            self.refresh();
            // 跳到尚未生成缩略图的页面时补一张，避免侧栏一直停在占位。
            self.ensure_thumbnail(index);
        }
    }

    /// 手动设置缩放倍率（会取消当前的显示模式）。
    pub fn set_zoom(&mut self, zoom: f64) {
        self.zoom.set(clamp_zoom(zoom));
        self.mode.set(DisplayMode::Custom);
        self.center_horizontally();
    }

    /// 缩放后把页面水平居中（页面比视口宽时让初始视野落在页面中间）。
    pub fn center_horizontally(&self) {
        spawn(async move {
            let _ = document::eval(
                "const center = () => {\n\
                   const stage = document.querySelector('.stage');\n\
                   if (!stage) return;\n\
                   const overflow = stage.scrollWidth - stage.clientWidth;\n\
                   stage.scrollLeft = overflow > 0 ? overflow / 2 : 0;\n\
                 };\n\
                 requestAnimationFrame(() => requestAnimationFrame(center));",
            )
            .await;
        });
    }

    /// 放大一档（10%，对齐到 10% 的整数倍）。
    pub fn zoom_in(&mut self) {
        let current = (self.zoom)();
        self.set_zoom(((current + 0.1) * 10.0).round() / 10.0);
    }

    /// 缩小一档（10%，对齐到 10% 的整数倍）。
    pub fn zoom_out(&mut self) {
        let current = (self.zoom)();
        self.set_zoom(((current - 0.1) * 10.0).round() / 10.0);
    }

    /// 切换显示模式，并按当前可用区域算出缩放倍率。
    pub fn set_mode(&mut self, mode: DisplayMode) {
        let zoom = zoom_for_mode(
            mode,
            (self.stage_size)(),
            &(self.page_sizes)(),
            (self.current_page)(),
            (self.zoom)(),
        );
        self.mode.set(mode);
        self.zoom.set(clamp_zoom(zoom));
        self.center_horizontally();
    }

    /// 当前页的显示尺寸（CSS px）。
    pub fn current_display_size(&self) -> (f64, f64) {
        let page = (self.page_sizes)()
            .get((self.current_page)())
            .copied()
            .unwrap_or((210.0, 297.0));
        page_display_size((self.zoom)(), page)
    }

    /// 记录页面区可用尺寸（由 PageStage 测量后写入）。
    pub fn set_stage_size(&mut self, size: (f64, f64)) {
        let changed = (size.0 - (self.stage_size)().0).abs() > 0.5
            || (size.1 - (self.stage_size)().1).abs() > 0.5;
        if !changed {
            return;
        }
        self.stage_size.set(size);
        // 自适应类模式跟着可用区域走（窗口缩放、侧栏折叠后重新贴合）。
        let mode = (self.mode)();
        if mode.is_fit() {
            let zoom = zoom_for_mode(
                mode,
                size,
                &(self.page_sizes)(),
                (self.current_page)(),
                (self.zoom)(),
            );
            self.zoom.set(clamp_zoom(zoom));
        }
    }

    /// 切换连续滚动视图；打开时只渲染目标页，其余页按滚动懒加载。
    pub fn toggle_continuous(&mut self) {
        let next = !(self.continuous)();
        self.continuous.set(next);
        if next {
            // 连续视图里「当前页」没有意义，自适应页面换成自适应宽度。
            if (self.mode)() == DisplayMode::FitPage {
                self.set_mode(DisplayMode::FitWidth);
            }
            let current = (self.current_page)();
            self.page_urls.set(vec![None; (self.page_count)()]);
            self.render_pages(current, current);
            // 从单页切到连续视图时，保持当前阅读位置而不是跳回第一页。
            self.scroll_to_page(current);
        } else {
            self.page_urls.set(Vec::new());
            self.scroll_to_top();
        }
    }

    /// 渲染 `[first, last]` 区间内还没缓存的页（连续视图懒加载用）。
    pub fn render_pages(&mut self, first: usize, last: usize) {
        // tile 模式下每页的可视部分由显示核心按需光栅化，不需要整页缓存。
        if self.tiles_enabled() {
            return;
        }
        let count = (self.page_count)();
        if count == 0 {
            return;
        }
        let last = last.min(count - 1);
        let mut urls = (self.page_urls)();
        if urls.len() != count {
            urls = vec![None; count];
        }
        let mut changed = false;
        {
            let mut session = self.session.write();
            let Some(session) = session.as_mut() else {
                return;
            };
            for (index, slot) in urls.iter_mut().enumerate().take(last + 1).skip(first) {
                if slot.is_none()
                    && let Ok(page) = session.render_page(index)
                {
                    *slot = Some(page.data_url());
                    changed = true;
                }
            }
        }
        if changed {
            self.page_urls.set(urls);
        }
    }

    /// 把页面区与缩略图列表的滚动位置归零（打开新文档、切换视图时用）。
    pub fn scroll_to_top(&self) {
        spawn(async move {
            let _ = document::eval(
                "const stage = document.querySelector('.stage');\n\
                 if (stage) { stage.scrollTop = 0; stage.scrollLeft = 0; }\n\
                 const list = document.querySelector('.page-list');\n\
                 if (list) list.scrollTop = 0;",
            )
            .await;
        });
    }

    /// 连续视图下把指定页滚到视口顶部。
    ///
    /// 等两帧再测量：一帧给 Dioxus 更新 `page_urls`，一帧给布局稳定；用
    /// `getBoundingClientRect` 相对滚动容器计算，避免 offsetParent 不确定。
    pub fn scroll_to_page(&self, index: usize) {
        spawn(async move {
            let _ = document::eval(&format!(
                "requestAnimationFrame(() => requestAnimationFrame(() => {{\n\
                   const stage = document.querySelector('.stage');\n\
                   const el = document.getElementById('ofd-page-{index}');\n\
                   if (!stage || !el) return;\n\
                   const style = getComputedStyle(stage);\n\
                   const padTop = parseFloat(style.paddingTop) || 0;\n\
                   const offset = el.getBoundingClientRect().top\n\
                                - stage.getBoundingClientRect().top\n\
                                + stage.scrollTop - padTop;\n\
                   stage.scrollTop = Math.max(0, offset);\n\
                 }}));"
            ))
            .await;
        });
    }

    /// 恢复适应宽度。
    pub fn reset_zoom(&mut self) {
        self.set_zoom(1.0);
    }

    /// 相对翻页。
    pub fn step(&mut self, delta: isize) {
        let target = {
            let session = self.session.read();
            session.as_ref().map(|session| {
                let count = session.page_count();
                if count == 0 {
                    return 0;
                }
                let current = session.current_page() as isize;
                (current + delta).clamp(0, count as isize - 1) as usize
            })
        };

        if let Some(index) = target {
            // 连续视图里翻页需要把目标页滚到视口顶部；单页视图不需要。
            if (self.continuous)() {
                self.jump_to_page(index);
            } else {
                self.go_to(index);
            }
        }
    }

    /// 执行跨页搜索。
    pub fn run_search(&mut self) {
        let query = (self.search_query)().trim().to_owned();
        self.search_error.set(None);
        if query.is_empty() {
            self.search_results.set(Vec::new());
            return;
        }
        let result = {
            let mut session = self.session.write();
            session.as_mut().map(|session| session.search(&query))
        };
        match result {
            Some(Ok(hits)) => self.search_results.set(hits),
            Some(Err(error)) => {
                self.search_results.set(Vec::new());
                self.search_error.set(Some(error.to_string()));
            }
            None => self.search_error.set(Some("尚未打开文档".to_owned())),
        }
    }

    /// 跳到搜索结果/大纲对应的页；连续视图下同时把目标页滚到视口顶部。
    pub fn jump_to_page(&mut self, page: usize) {
        self.go_to(page);
        if (self.continuous)() {
            self.scroll_to_page(page);
        }
    }

    /// 执行跨页选择。
    pub fn run_selection(&mut self) {
        self.selection_error.set(None);
        self.selection_result.set(None);

        let start_page = parse_page(&(self.selection_start_page)());
        let start_char = parse_char(&(self.selection_start_char)());
        let end_page = parse_page(&(self.selection_end_page)());
        let end_char = parse_char(&(self.selection_end_char)());
        let (Some(start_page), Some(start_char), Some(end_page), Some(end_char)) =
            (start_page, start_char, end_page, end_char)
        else {
            self.selection_error
                .set(Some("页码或字符偏移无效".to_owned()));
            return;
        };

        let result = {
            let mut session = self.session.write();
            session
                .as_mut()
                .map(|session| session.selection_text(start_page, start_char, end_page, end_char))
        };
        match result {
            Some(Ok(text)) => self.selection_result.set(Some(text)),
            Some(Err(error)) => self.selection_error.set(Some(error.to_string())),
            None => self.selection_error.set(Some("尚未打开文档".to_owned())),
        }
    }

    /// 设置缩略图渲染参数；已打开文档时立即重新生成。
    pub fn set_thumbnail_options(&mut self, options: ThumbnailOptions) {
        self.thumbnail_options = options;

        if let Some(session) = self.session.write().as_mut() {
            session.set_thumbnail_options(options);
        }

        self.restart_thumbnails();
    }

    /// 当前缩略图渲染参数。
    pub fn thumbnail_options(&self) -> ThumbnailOptions {
        self.thumbnail_options
    }

    /// 当前文档/页面是否缺少字体。
    pub fn has_missing_fonts(&self) -> bool {
        let session = self.session.read();
        session
            .as_ref()
            .is_some_and(|session| session.has_missing_fonts())
    }

    /// 当前文档声明的字体名称。
    pub fn font_names(&mut self) -> Vec<String> {
        let mut session = self.session.write();
        session
            .as_mut()
            .and_then(|session| session.font_names().ok())
            .unwrap_or_default()
    }

    /// 注入本机字体并重新渲染当前页。
    pub fn load_local_fonts(&mut self, fonts: Vec<(String, Vec<u8>)>) {
        self.load_local_fonts_with_fallback(fonts, None);
    }

    pub fn load_local_fonts_with_fallback(
        &mut self,
        fonts: Vec<(String, Vec<u8>)>,
        fallback: Option<Vec<u8>>,
    ) {
        self.load_local_fonts_with_fallback_shared(
            fonts
                .into_iter()
                .map(|(names, bytes)| (names, Arc::from(bytes)))
                .collect(),
            fallback.map(Arc::from),
        );
    }

    /// 注入本机字体（共享字节）。
    ///
    /// 桌面端同时有「文本会话」和「tile 显示核心」两份文档，字体字节用 [`Arc`]
    /// 共享后只保留一份，避免为了两边都能渲染而复制整套 CJK 字体。
    pub fn load_local_fonts_with_fallback_shared(
        &mut self,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) {
        let applied = {
            let mut session = self.session.write();
            session.as_mut().is_some_and(|session| {
                if let Some(fallback) = fallback {
                    let _ = session.set_fallback_font_shared(fallback);
                }
                session.set_local_fonts_shared(fonts).is_ok()
            })
        };

        if applied {
            self.refresh();
            self.restart_thumbnails();
        } else {
            self.error
                .set(Some("请先打开 OFD、PDF 或 DOCX 文档".to_owned()));
        }
    }

    pub fn set_font_policy(&mut self, policy: FontMatchPolicy) {
        self.font_policy.set(policy.clone());

        let applied = {
            let mut session = self.session.write();
            session.as_mut().is_some_and(|session| {
                session.set_font_policy(policy);
                true
            })
        };

        if applied {
            self.refresh();
            self.restart_thumbnails();
        }
    }

    pub fn font_policy(&self) -> FontMatchPolicy {
        (self.font_policy)()
    }

    /// 当前错误文本。
    pub fn error_text(&self) -> Option<String> {
        (self.error)()
    }

    /// 读取附件内容；失败时返回可展示的错误文案。
    pub fn attachment_bytes(&mut self, id: AttachmentId) -> Result<Vec<u8>, String> {
        let mut session = self.session.write();
        match session.as_mut() {
            Some(session) => session
                .attachment_bytes(id)
                .map_err(|error| error.to_string()),
            None => Err("尚未打开文档".to_owned()),
        }
    }

    /// 是否已打开文档。
    pub fn has_document(&self) -> bool {
        (self.page_count)() > 0
    }

    fn restart_thumbnails(&mut self) {
        // 字体/文档还没就绪时不生成缩略图，避免先出现一批缺字的小图。
        if (self.loading_message)().is_some() {
            return;
        }
        let count = (self.page_count)();
        let epoch = (self.thumbnail_epoch)() + 1;
        self.thumbnail_epoch.set(epoch);
        self.thumbnail_queue.set(Vec::new());
        self.thumbnail_running.set(false);

        if !self.generate_thumbnails {
            self.thumbnails.set(Vec::new());
            return;
        }

        // 以当前页为中心先做首屏，其余等侧栏滚动到可见位置再按需生成。
        let current = (self.current_page)();
        self.thumbnails.set(vec![None; count]);
        self.thumbnail_anchor.set(current);
        let half = THUMBNAIL_INITIAL / 2;
        let start = current.saturating_sub(half);
        let end = (start + THUMBNAIL_INITIAL).min(count);
        for page in start..end {
            self.enqueue_thumbnail(page);
        }
        self.pump_thumbnails();
    }

    /// 侧栏报告当前可见的缩略图范围（含两端），按需生成并调整优先级。
    ///
    /// 只有可见范围（外加少量预取）会进入队列，不再从头按页序补齐。
    pub fn request_thumbnails(&mut self, first: usize, last: usize) {
        let count = (self.page_count)();
        if count == 0 || !self.generate_thumbnails || last < first {
            return;
        }
        let first = first.min(count - 1);
        let last = last.min(count - 1);
        self.thumbnail_anchor.set((first + last) / 2);
        let start = first.saturating_sub(THUMBNAIL_MARGIN);
        let end = (last + THUMBNAIL_MARGIN).min(count - 1);
        for page in start..=end {
            self.enqueue_thumbnail(page);
        }
        // 快速拖动时锚点一直在变，队列里旧顺序已经过时；重新按新锚点排序并裁掉
        // 远处的页，否则可见的几页会排在队尾、看起来「不更新」。
        self.reprioritize_thumbnails();
        self.pump_thumbnails();
    }

    /// 按当前锚点重排队列并裁掉远处的页。
    fn reprioritize_thumbnails(&mut self) {
        let anchor = (self.thumbnail_anchor)();
        let mut queue = self.thumbnail_queue.write();
        queue.sort_by_key(|page| page.abs_diff(anchor));
        queue.truncate(THUMBNAIL_QUEUE_LIMIT);
    }

    /// 把一页加入缩略图队列（按离可视区域中心的距离插入）。
    fn enqueue_thumbnail(&mut self, page: usize) {
        let count = (self.page_count)();
        if page >= count {
            return;
        }
        let cached = {
            let slots = self.thumbnails.read();
            slots.get(page).is_some_and(|slot| slot.is_some())
        };
        if cached {
            return;
        }
        let anchor = (self.thumbnail_anchor)();
        let mut queue = self.thumbnail_queue.write();
        if queue.contains(&page) {
            return;
        }
        let position = queue
            .iter()
            .position(|queued| queued.abs_diff(anchor) > page.abs_diff(anchor))
            .unwrap_or(queue.len());
        queue.insert(position, page);
    }

    /// 缩略图后台任务：一次生成一张、生成完让出一帧，避免长时间占住主线程。
    fn pump_thumbnails(&mut self) {
        if (self.thumbnail_running)() {
            return;
        }
        self.thumbnail_running.set(true);
        let mut handle = *self;
        // 用根作用域任务：侧栏面板切换会销毁组件作用域，任务被取消会把
        // `thumbnail_running` 永久卡在 true，之后再也不生成缩略图。
        spawn(async move {
            // 先等一帧：让主页面/当前页 tile 先出，缩略图靠后。
            let _ = document::eval(
                "await new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve, 0)));",
            )
            .await;

            loop {
                let next = {
                    let mut queue = handle.thumbnail_queue.write();
                    if queue.is_empty() {
                        None
                    } else {
                        Some(queue.remove(0))
                    }
                };
                let Some(page) = next else {
                    break;
                };

                let epoch = (handle.thumbnail_epoch)();
                let thumbnail = {
                    let mut session = handle.session.write();
                    session.as_mut().and_then(|session| {
                        let thumbnail = session.render_thumbnail(page).ok();
                        // 缩略图会把整页内容（图片解码结果）读进缓存；一张小图
                        // 不值得把整页留在内存里，渲染完就释放，按需再解析。
                        session.clear_page_cache();
                        thumbnail
                    })
                };
                if (handle.thumbnail_epoch)() != epoch {
                    break;
                }

                if let Some(thumbnail) = thumbnail {
                    {
                        let mut slots = handle.thumbnails.write();
                        if let Some(slot) = slots.get_mut(page) {
                            *slot = Some(thumbnail.data_url());
                        }
                    }
                    let mut handle = handle;
                    handle.evict_thumbnails();
                }

                // 每张都让出一帧：tile 渲染和用户交互优先。
                let _ = document::eval(
                    "await new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve, 0)));",
                )
                .await;
            }

            handle.thumbnail_running.set(false);
            // 队列可能在本轮结束前又进了新请求，接着跑。
            if !(handle.thumbnail_queue)().is_empty() {
                let mut handle = handle;
                handle.pump_thumbnails();
            } else if let Some(session) = handle.session.write().as_mut() {
                // 缩略图阶段的图片解码/字体缓存放掉，回到阅读时按需重建。
                session.clear_render_caches();
            }
        });
    }

    /// 缓存超限时淘汰离可视区域中心最远的缩略图。
    fn evict_thumbnails(&mut self) {
        let anchor = (self.thumbnail_anchor)();
        let mut slots = self.thumbnails.write();
        let mut cached: Vec<usize> = slots
            .iter()
            .enumerate()
            .filter_map(|(page, slot)| slot.as_ref().map(|_| page))
            .collect();
        if cached.len() <= THUMBNAIL_CACHE_LIMIT {
            return;
        }
        // 离可视区域越远越先淘汰；可见范围内的不会被淘汰。
        cached.sort_by_key(|page| std::cmp::Reverse(page.abs_diff(anchor)));
        let excess = cached.len() - THUMBNAIL_CACHE_LIMIT;
        for page in cached.into_iter().take(excess) {
            if let Some(slot) = slots.get_mut(page) {
                *slot = None;
            }
        }
    }

    /// 确保某一页的缩略图已生成（跳到远处页面时用）。
    fn ensure_thumbnail(&mut self, index: usize) {
        if !self.generate_thumbnails {
            return;
        }
        // 跳页时以目标页为新锚点：队列里旧的「近处页」已经没意义了。
        self.thumbnail_anchor.set(index);
        self.enqueue_thumbnail(index);
        self.reprioritize_thumbnails();
        self.pump_thumbnails();
    }

    /// 侧栏面板重新挂载时重置后台任务标记。
    ///
    /// 任务是在组件作用域里 spawn 的：面板关闭会取消任务，标记可能停在 true；
    /// 重置后新的可见范围请求才能重新启动任务。
    pub fn reset_thumbnail_worker(&mut self) {
        self.thumbnail_running.set(false);
    }
}

fn parse_page(value: &str) -> Option<usize> {
    value
        .trim()
        .parse::<usize>()
        .ok()
        .and_then(|value| value.checked_sub(1))
}

fn parse_char(value: &str) -> Option<u32> {
    value.trim().parse::<u32>().ok()
}

#[cfg(test)]
mod tests {
    use super::{
        DisplayMode, FIT_SLACK, PX_PER_MM, actual_size, clamp_zoom, page_display_size,
        zoom_for_mode,
    };

    fn a4() -> (f64, f64) {
        (210.0, 297.0)
    }

    #[test]
    fn actual_size_uses_96_dpi() {
        let size = page_display_size(1.0, a4());
        // 显示尺寸取整到整像素，允许 1px 误差。
        assert!((size.0 - 210.0 * PX_PER_MM).abs() <= 1.0, "宽: {size:?}");
        assert!((size.1 - 297.0 * PX_PER_MM).abs() <= 1.0, "高: {size:?}");
        let raw = actual_size(a4());
        assert!((raw.0 - 793.7).abs() < 1.0, "A4 宽约 794px: {raw:?}");
    }

    #[test]
    fn fit_width_uses_the_widest_page() {
        // 第二页宽 420mm：按它铺满 800px 宽，第一页只会占 400px。
        let pages = [(210.0, 297.0), (420.0, 297.0)];
        let zoom = zoom_for_mode(DisplayMode::FitWidth, (800.0, 600.0), &pages, 0, 1.0);
        let first = page_display_size(zoom, pages[0]);
        let second = page_display_size(zoom, pages[1]);
        // 留 FIT_SLACK 余量，所以是 798 而不是 800；取整后不会超过可用宽度。
        assert!(second.0 <= 800.0, "不应超过可用宽度: {second:?}");
        assert!(
            (second.0 - (800.0 - FIT_SLACK)).abs() <= 1.0,
            "最宽页应铺满: {second:?}"
        );
        assert!(
            (first.0 - second.0 / 2.0).abs() <= 1.0,
            "窄页按同一倍率: {first:?}"
        );
    }

    #[test]
    fn fit_height_uses_the_tallest_page() {
        let pages = [(210.0, 297.0), (210.0, 594.0)];
        let zoom = zoom_for_mode(DisplayMode::FitHeight, (800.0, 600.0), &pages, 0, 1.0);
        let second = page_display_size(zoom, pages[1]);
        assert!(second.1 <= 600.0, "不应超过可用高度: {second:?}");
        assert!(
            (second.1 - (600.0 - FIT_SLACK)).abs() <= 1.0,
            "最高页应铺满: {second:?}"
        );
    }

    #[test]
    fn fit_page_uses_the_current_page() {
        let pages = [(210.0, 297.0), (210.0, 594.0)];
        let first = zoom_for_mode(DisplayMode::FitPage, (800.0, 600.0), &pages, 0, 1.0);
        let second = zoom_for_mode(DisplayMode::FitPage, (800.0, 600.0), &pages, 1, 1.0);
        assert!(
            first > second,
            "长页的自适应页面倍率更小: {first} vs {second}"
        );
        // 第一页：整页在视口内且有一边贴边。
        let size = page_display_size(first, pages[0]);
        assert!(
            size.0 <= 800.0 && size.1 <= 600.0,
            "整页应在视口内: {size:?}"
        );
        assert!(
            (size.1 - (600.0 - FIT_SLACK)).abs() <= 1.0,
            "高度贴边: {size:?}"
        );
    }

    #[test]
    fn actual_size_mode_ignores_the_viewport() {
        let zoom = zoom_for_mode(DisplayMode::ActualSize, (400.0, 300.0), &[a4()], 0, 3.0);
        assert!((zoom - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn manual_zoom_is_clamped() {
        assert_eq!(clamp_zoom(1.0), 1.0);
        assert_eq!(clamp_zoom(0.01), 0.1);
        assert_eq!(clamp_zoom(9.0), 8.0);
        assert_eq!(clamp_zoom(f64::NAN), 1.0);
    }
}
