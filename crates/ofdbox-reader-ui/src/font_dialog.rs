//! 字体加载提示弹框。

use dioxus::prelude::*;

/// 字体提示弹框 props。
#[derive(Props, Clone, PartialEq)]
pub struct FontDialogProps {
    /// 是否需要用户授权访问本机字体。
    pub prompt: bool,
    /// 当前字体加载状态。
    pub status: Option<String>,
    /// 用户选择加载字体。
    pub on_load: EventHandler<()>,
    /// 关闭弹框。
    pub on_close: EventHandler<()>,
}

/// 显示字体权限请求和加载结果。
#[component]
pub fn FontDialog(props: FontDialogProps) -> Element {
    let prompt = props.prompt;
    let status = props.status.clone();
    let on_load = props.on_load;
    let on_close = props.on_close;

    // 只有真正需要授权时才弹框；已授权后的成功/未匹配结果保持静默。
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
