use dioxus::prelude::*;

/// 文件选择按钮的 props。
#[derive(Props, Clone, PartialEq)]
pub struct OpenFileButtonProps {
    /// 按钮文案。
    #[props(default = "打开文档")]
    pub label: &'static str,
    /// 读取到文件后回调 `(文件名, 字节)`。
    pub on_load: EventHandler<(String, Vec<u8>)>,
}

/// 跨桌面/移动端的文件选择按钮。
///
/// 内部使用隐藏的 `<input type="file">`，点击 label 打开系统文件选择器。
#[component]
pub fn OpenFileButton(props: OpenFileButtonProps) -> Element {
    rsx! {
        label { class: "open-file",
            "{props.label}"
            input {
                r#type: "file",
                accept: ".ofd,.pdf,.docx,application/ofd,application/pdf,application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                style: "display: none",
                onchange: move |event| async move {
                    if let Some(file) = event.files().into_iter().next() {
                        let name = file.name();
                        if let Ok(bytes) = file.read_bytes().await {
                            props.on_load.call((name, bytes.to_vec()));
                        }
                    }
                },
            }
        }
    }
}
