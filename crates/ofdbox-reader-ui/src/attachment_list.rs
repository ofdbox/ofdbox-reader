//! Attachment list: name, format, size and save-as.

use dioxus::prelude::*;

use crate::ReaderHandle;

/// Attachment list component shared by the sidebar and the floating panel.
#[component]
pub fn AttachmentList(reader: ReaderHandle, on_save: EventHandler<(String, Vec<u8>)>) -> Element {
    let attachments = (reader.attachments)();
    let mut error = use_signal(|| None::<String>);
    if attachments.is_empty() {
        return rsx! {
            div { class: "panel-empty", "本文档没有附件" }
        };
    }

    rsx! {
        div { class: "attach-body",
            if let Some(message) = error() {
                div { class: "float-error", "{message}" }
            }
            ul { class: "attach-list",
                for (index, attachment) in attachments.iter().enumerate() {
                    {
                        let id = attachment.id;
                        let name = attachment.name.clone();
                        let format = attachment.format.clone().unwrap_or_default();
                        let size = format_size(attachment.size);
                        rsx! {
                            li { key: "{index}", class: "attach-item",
                                span { class: "attach-name", title: "{name}", "{name}" }
                                span { class: "attach-meta", "{format} {size}" }
                                button {
                                    class: "attach-save",
                                    onclick: move |_| {
                                        let mut reader = reader;
                                        match reader.attachment_bytes(id) {
                                            Ok(bytes) => {
                                                on_save.call((name.clone(), bytes));
                                                error.set(None);
                                            }
                                            Err(message) => error.set(Some(message)),
                                        }
                                    },
                                    "保存"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Format an attachment size from bytes.
fn format_size(size: u64) -> String {
    if size == 0 {
        "大小未知".to_owned()
    } else if size < 1024 {
        format!("{size} B")
    } else if size < 1024 * 1024 {
        format!("{:.1} KB", size as f64 / 1024.0)
    } else {
        format!("{:.1} MB", size as f64 / (1024.0 * 1024.0))
    }
}
