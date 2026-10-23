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
    thumbnail_epoch: Signal<u64>,
    generate_thumbnails: bool,
    thumbnail_options: ThumbnailOptions,
    font_policy: Signal<FontMatchPolicy>,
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
        thumbnail_epoch: use_signal(|| 0u64),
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
        let result = session.open_bytes_with_password(bytes.clone(), password.as_deref());

        match result {
            Ok(count) => {
                self.outline.set(session.outline().to_vec());
                self.attachments.set(session.attachments().to_vec());
                *self.session.write() = Some(session);
                self.page_count.set(count);
                self.current_page.set(0);
                self.file_name.set(Some(name));
                self.password_pending.set(None);
                self.password_error.set(None);
                self.refresh();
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

    /// 重新渲染当前页。
    pub fn refresh(&mut self) {
        self.loading.set(true);
        // 换页或换文档后旧的选中状态失效。
        self.selection_rects.set(Vec::new());
        self.selected_text.set(None);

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
        }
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
            self.go_to(index);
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

    /// 跳到搜索结果所在页。
    pub fn jump_to_page(&mut self, page: usize) {
        self.go_to(page);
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
        let applied = {
            let mut session = self.session.write();
            session.as_mut().is_some_and(|session| {
                if let Some(fallback) = fallback {
                    let _ = session.set_fallback_font(fallback);
                }
                session.set_local_fonts(fonts).is_ok()
            })
        };

        if applied {
            self.refresh();
            self.restart_thumbnails();
        } else {
            self.error.set(Some("请先打开 OFD 或 PDF 文档".to_owned()));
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
        let count = (self.page_count)();
        let epoch = (self.thumbnail_epoch)() + 1;
        self.thumbnail_epoch.set(epoch);

        if !self.generate_thumbnails {
            self.thumbnails.set(Vec::new());
            return;
        }

        self.thumbnails.set(vec![None; count]);
        self.spawn_thumbnail_task(count, epoch);
    }

    fn spawn_thumbnail_task(&self, count: usize, epoch: u64) {
        let mut handle = *self;

        spawn(async move {
            for index in 0..count {
                if (handle.thumbnail_epoch)() != epoch {
                    return;
                }

                let thumbnail = {
                    let mut session = handle.session.write();
                    session
                        .as_mut()
                        .and_then(|session| session.render_thumbnail(index).ok())
                };

                if (handle.thumbnail_epoch)() != epoch {
                    return;
                }

                if let Some(page) = thumbnail {
                    let url = page.data_url();
                    if let Some(slot) = handle.thumbnails.write().get_mut(index) {
                        *slot = Some(url);
                    }
                }

                // 让出一次宏任务，保证缩略图逐个出现而不是整段阻塞 UI。
                let _ =
                    document::eval("await new Promise((resolve) => setTimeout(resolve, 0));").await;
            }
        });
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
