use dioxus::prelude::*;
use ofdbox_reader_core::{FontMatchPolicy, ReaderSession, ThumbnailOptions};

/// 阅读器状态与操作入口。
#[derive(Clone, Copy)]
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
    /// 每页缩略图（PNG data URL）。
    pub thumbnails: Signal<Vec<Option<String>>>,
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
        thumbnails: use_signal(Vec::new),
        thumbnail_epoch: use_signal(|| 0u64),
        generate_thumbnails,
        thumbnail_options: ThumbnailOptions::default(),
        font_policy: use_signal(FontMatchPolicy::default),
    }
}

impl ReaderHandle {
    /// 打开内存中的 OFD 文件。
    pub fn open_bytes(&mut self, name: String, bytes: Vec<u8>) {
        self.loading.set(true);
        self.error.set(None);

        let mut session = ReaderSession::default();
        session.set_thumbnail_options(self.thumbnail_options);
        session.set_font_policy((self.font_policy)());
        let result = session.open_bytes(bytes);

        if result.is_ok() {
            *self.session.write() = Some(session);
        }

        match result {
            Ok(count) => {
                self.page_count.set(count);
                self.current_page.set(0);
                self.file_name.set(Some(name));
                self.refresh();
                self.restart_thumbnails();
            }
            Err(error) => {
                self.error.set(Some(error.to_string()));
                self.loading.set(false);
            }
        }
    }

    /// 重新渲染当前页。
    pub fn refresh(&mut self) {
        self.loading.set(true);

        let result = {
            let mut session = self.session.write();
            session.as_mut().map(ReaderSession::render_current)
        };

        match result {
            Some(Ok(page)) => {
                self.page_url.set(Some(page.data_url()));
                self.error.set(None);
            }
            Some(Err(error)) => {
                self.page_url.set(None);
                self.error.set(Some(error.to_string()));
            }
            None => {
                self.page_url.set(None);
                self.error.set(Some("尚未打开文档".to_owned()));
            }
        }

        self.loading.set(false);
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
            self.error.set(Some("请先打开 OFD 文档".to_owned()));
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
