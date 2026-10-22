//! OFDBox Reader 的共享 UI 层。
//!
//! 这里只放桌面端和移动端都复用的组件、主题和状态 hook；
//! 具体页面布局由 `desktop` / `mobile` 两个入口 crate 各自实现。

use dioxus::prelude::*;

mod font_dialog;
mod open_file;
mod page_stage;
mod password_dialog;
mod theme;
mod thumbnail_list;
mod use_reader;
#[cfg(debug_assertions)]
mod verify_panel;

pub use font_dialog::{FontDialog, FontDialogProps};
pub use ofdbox_reader_core::{FontMatchPolicy, SearchHitInfo, ThumbnailOptions};
pub use open_file::{OpenFileButton, OpenFileButtonProps};
pub use page_stage::{PageStage, PageStageProps};
pub use password_dialog::{PasswordDialog, PasswordDialogProps};
pub use theme::{READER_CSS, ReaderStyles};
pub use thumbnail_list::{ThumbnailList, ThumbnailListProps};
pub use use_reader::{ReaderHandle, use_reader, use_reader_with_thumbnails};
#[cfg(debug_assertions)]
pub use verify_panel::{VerifyPanel, VerifyPanelProps};

/// 仅在调试构建中显示跨页验证面板。
#[cfg(debug_assertions)]
#[component]
pub fn DebugVerifyPanel(reader: ReaderHandle, on_open: EventHandler<(String, Vec<u8>)>) -> Element {
    rsx! {
        VerifyPanel { reader, on_open }
    }
}

/// release 构建中不渲染验证面板。
#[cfg(not(debug_assertions))]
#[component]
pub fn DebugVerifyPanel(reader: ReaderHandle, on_open: EventHandler<(String, Vec<u8>)>) -> Element {
    let _ = (reader, on_open);
    rsx! {}
}
