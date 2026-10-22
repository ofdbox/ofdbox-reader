//! 加密文档的密码输入弹框。

use dioxus::prelude::*;

/// 密码输入弹框 props。
#[derive(Props, Clone, PartialEq)]
pub struct PasswordDialogProps {
    /// 上一次密码错误的提示。
    pub message: Option<String>,
    /// 提交密码。
    pub on_submit: EventHandler<String>,
    /// 取消打开。
    pub on_cancel: EventHandler<()>,
}

/// 请求打开密码。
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
