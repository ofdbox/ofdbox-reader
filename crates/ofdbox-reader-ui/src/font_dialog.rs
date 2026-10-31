//! Font loading prompt dialog.

use dioxus::prelude::*;

/// Font prompt dialog props.
#[derive(Props, Clone, PartialEq)]
pub struct FontDialogProps {
    /// Whether user permission is needed to access local fonts.
    pub prompt: bool,
    /// Current font loading status.
    pub status: Option<String>,
    /// The user chose to load fonts.
    pub on_load: EventHandler<()>,
    /// Close the dialog.
    pub on_close: EventHandler<()>,
}

/// Show the font permission request and loading result.
#[component]
pub fn FontDialog(props: FontDialogProps) -> Element {
    let prompt = props.prompt;
    let status = props.status.clone();
    let on_load = props.on_load;
    let on_close = props.on_close;

    // Prompt only when permission is required; later success/no-match results stay silent.
    if !prompt {
        return rsx! {};
    }

    rsx! {
        div { class: "font-modal-backdrop",
            div { class: "font-modal",
                h3 { "需要访问本机字体" }
                p { "文档缺少字体。允许 Reader 读取本机字体，加载后会重新渲染当前页。" }
                if let Some(status) = status {
                    p { class: "font-modal-status", "{status}" }
                }
                div { class: "font-modal-actions",
                    button {
                        class: "font-modal-primary",
                        onclick: move |_| on_load.call(()),
                        "允许并加载"
                    }
                    button {
                        onclick: move |_| on_close.call(()),
                        "忽略"
                    }
                }
            }
        }
    }
}
