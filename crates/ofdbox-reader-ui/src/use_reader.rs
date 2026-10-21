use dioxus::prelude::*;
use ofdbox_reader_core::ReaderSession;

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
}

/// 在组件中创建阅读器状态。
pub fn use_reader() -> ReaderHandle {
    ReaderHandle {
        session: use_signal(|| None::<ReaderSession>),
        page_url: use_signal(|| None::<String>),
        error: use_signal(|| None::<String>),
        loading: use_signal(|| false),
        page_count: use_signal(|| 0usize),
        current_page: use_signal(|| 0usize),
        file_name: use_signal(|| None::<String>),
    }
}

impl ReaderHandle {
    /// 打开内存中的 OFD 文件。
    pub fn open_bytes(&mut self, name: String, bytes: Vec<u8>) {
        self.loading.set(true);
        self.error.set(None);

        let mut session = ReaderSession::default();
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
        let applied = {
            let mut session = self.session.write();
            session
                .as_mut()
                .is_some_and(|session| session.set_local_fonts(fonts).is_ok())
        };

        if applied {
            self.refresh();
        } else {
            self.error.set(Some("请先打开 OFD 文档".to_owned()));
        }
    }

    /// 当前错误文本。
    pub fn error_text(&self) -> Option<String> {
        (self.error)()
    }

    /// 是否已打开文档。
    pub fn has_document(&self) -> bool {
        (self.page_count)() > 0
    }
}
