//! Password dialog for encrypted documents.

use dioxus::prelude::*;

/// Password dialog props.
#[derive(Props, Clone, PartialEq)]
pub struct PasswordDialogProps {
    /// Message from the previous wrong password attempt.
    pub message: Option<String>,
    /// Submit the password.
    pub on_submit: EventHandler<String>,
    /// Cancel opening.
    pub on_cancel: EventHandler<()>,
}

/// Prompt for the open password.
#[component]
pub fn PasswordDialog(props: PasswordDialogProps) -> Element {
    let mut value = use_signal(String::new);
    let message = props.message.clone();
    let on_submit = props.on_submit;
    let on_cancel = props.on_cancel;

    rsx! {
        div { class: "font-modal-backdrop",
            div { class: "font-modal",
                h3 { "文档已加密" }
                p { "请输入打开文档的密码。" }
                if let Some(message) = message {
                    p { class: "font-modal-status", "{message}" }
                }
                input {
                    class: "password-input",
                    r#type: "password",
                    value: "{value}",
                    autofocus: true,
                    oninput: move |event| value.set(event.value()),
                    onkeydown: move |event| {
                        if event.key() == Key::Enter {
                            on_submit.call(value());
                        }
                    },
                }
                div { class: "font-modal-actions",
                    button {
                        class: "font-modal-primary",
                        onclick: move |_| on_submit.call(value()),
                        "打开"
                    }
                    button {
                        onclick: move |_| on_cancel.call(()),
                        "取消"
                    }
                }
            }
        }
    }
}
