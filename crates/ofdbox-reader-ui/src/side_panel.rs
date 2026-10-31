//! Sidebar panel: single entry for thumbnails, outline and attachments.

use dioxus::prelude::*;

use crate::{AttachmentList, OutlineTree, ReaderHandle, ThumbnailList};

/// Sidebar panel kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidePanelKind {
    /// Page thumbnails.
    Thumbnails,
    /// Document outline.
    Outline,
    /// Attachment list.
    Attachments,
}

impl SidePanelKind {
    /// Panel title.
    pub fn title(self) -> &'static str {
        match self {
            Self::Thumbnails => "缩略图",
            Self::Outline => "大纲",
            Self::Attachments => "附件",
        }
    }
}

/// Sidebar icon button; clicking switches the panel, clicking again collapses it.
#[component]
pub fn SidePanelButton(kind: SidePanelKind, active: bool, on_click: EventHandler<()>) -> Element {
    rsx! {
        button {
            class: if active { "rail-button active" } else { "rail-button" },
            title: "{kind.title()}",
            onclick: move |_| on_click.call(()),
            { kind.icon() }
        }
    }
}

impl SidePanelKind {
    /// Panel icon.
    pub fn icon(self) -> Element {
        match self {
            Self::Thumbnails => rsx! {
                svg {
                    width: "20",
                    height: "20",
                    view_box: "0 0 24 24",
                    fill: "none",
                    stroke: "currentColor",
                    stroke_width: "1.7",
                    rect { x: "4", y: "4", width: "16", height: "16", rx: "2" }
                    line { x1: "4", y1: "10", x2: "20", y2: "10" }
                    line { x1: "10", y1: "10", x2: "10", y2: "20" }
                }
            },
            Self::Outline => rsx! {
                svg {
                    width: "20",
                    height: "20",
                    view_box: "0 0 24 24",
                    fill: "none",
                    stroke: "currentColor",
                    stroke_width: "1.7",
                    line { x1: "4", y1: "6", x2: "20", y2: "6" }
                    line { x1: "8", y1: "12", x2: "20", y2: "12" }
                    line { x1: "12", y1: "18", x2: "20", y2: "18" }
                }
            },
            Self::Attachments => rsx! {
                svg {
                    width: "20",
                    height: "20",
                    view_box: "0 0 24 24",
                    fill: "none",
                    stroke: "currentColor",
                    stroke_width: "1.7",
                    stroke_linecap: "round",
                    path { d: "M9 12.5l5.2-5.2a3.2 3.2 0 0 1 4.6 4.6l-7.4 7.4a5 5 0 0 1-7.1-7.1l7-7" }
                }
            },
        }
    }
}

/// Panel body; switching kinds only replaces the content, the frame stays.
#[component]
pub fn SidePanelBody(
    kind: SidePanelKind,
    reader: ReaderHandle,
    on_save_attachment: EventHandler<(String, Vec<u8>)>,
) -> Element {
    match kind {
        SidePanelKind::Thumbnails => rsx! {
            ThumbnailList {
                page_count: reader.page_count,
                current: reader.current_page,
                thumbnails: reader.thumbnails,
                on_select: move |index| {
                    let mut reader = reader;
                    reader.jump_to_page(index);
                },
                on_visible: move |(first, last)| {
                    let mut reader = reader;
                    reader.request_thumbnails(first, last);
                },
                on_mount: move |_| {
                    let mut reader = reader;
                    reader.reset_thumbnail_worker();
                },
            }
        },
        SidePanelKind::Outline => rsx! {
            OutlineTree { reader }
        },
        SidePanelKind::Attachments => rsx! {
            AttachmentList { reader, on_save: on_save_attachment }
        },
    }
}
