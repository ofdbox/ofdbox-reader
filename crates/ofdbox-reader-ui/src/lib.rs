//! Shared UI layer of OFDBox Reader.
//!
//! It holds components, theme and state hooks shared by desktop and mobile;
//! page layouts live in the `desktop` and `mobile` entry crates.

mod attachment_list;
mod floating_panel;
mod font_dialog;
mod open_file;
mod outline_tree;
mod page_stage;
mod password_dialog;
mod settings_dialog;
mod side_panel;
mod theme;
mod thumbnail_list;
mod toolbar;
mod use_reader;
pub mod web_tiles;

pub use attachment_list::AttachmentList;
pub use floating_panel::{FloatingPanel, FloatingPanelProps};
pub use font_dialog::{FontDialog, FontDialogProps};
pub use ofdbox_reader_core::{CompactLevel, FontMatchPolicy, SearchHitInfo, ThumbnailOptions};
pub use open_file::{OpenFileButton, OpenFileButtonProps};
pub use outline_tree::OutlineTree;
pub use page_stage::{PageStage, PageStageProps};
pub use password_dialog::{PasswordDialog, PasswordDialogProps};
pub use settings_dialog::SettingsDialog;
pub use side_panel::{SidePanelBody, SidePanelButton, SidePanelKind};
pub use theme::{READER_CSS, ReaderStyles};
pub use thumbnail_list::{ThumbnailList, ThumbnailListProps};
pub use toolbar::ReaderToolbar;
pub use use_reader::{
    DisplayMode, ReaderHandle, clamp_zoom, page_display_size, use_reader,
    use_reader_with_thumbnails,
};
