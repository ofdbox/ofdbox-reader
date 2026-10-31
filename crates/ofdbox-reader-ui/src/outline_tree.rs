//! Outline tree: recursive hierarchy with page numbers, click to jump, current page highlighted.

use dioxus::prelude::*;

use ofdbox_reader_core::OutlineItem;

use crate::ReaderHandle;

/// Outline tree component shared by the sidebar and the floating panel.
#[component]
pub fn OutlineTree(reader: ReaderHandle) -> Element {
    let outline = (reader.outline)();
    let current = (reader.current_page)();
    if outline.is_empty() {
        return rsx! {
            div { class: "panel-empty", "本文档没有大纲" }
        };
    }

    rsx! {
        { outline_nodes(&outline, reader, current, 0) }
    }
}

/// Render outline nodes recursively.
fn outline_nodes(
    items: &[OutlineItem],
    reader: ReaderHandle,
    current: usize,
    depth: usize,
) -> Element {
    rsx! {
        ul { class: if depth == 0 { "outline-list" } else { "outline-list nested" },
            for (index, item) in items.iter().enumerate() {
                {
                    let page = item.destination.page;
                    let title = item.title.clone();
                    let children = item.children.clone();
                    rsx! {
                        li { key: "{index}",
                            button {
                                class: if page == current { "outline-item active" } else { "outline-item" },
                                onclick: move |_| {
                                    let mut reader = reader;
                                    reader.jump_to_page(page);
                                },
                                span { class: "outline-title", "{title}" }
                                span { class: "outline-page", "{page + 1}" }
                            }
                            if !children.is_empty() {
                                { outline_nodes(&children, reader, current, depth + 1) }
                            }
                        }
                    }
                }
            }
        }
    }
}
