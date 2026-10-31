use dioxus::prelude::*;

/// File picker button props.
#[derive(Props, Clone, PartialEq)]
pub struct OpenFileButtonProps {
    /// Button label.
    #[props(default = "打开文档")]
    pub label: &'static str,
    /// Called with `(file name, bytes)` once a file is read.
    pub on_load: EventHandler<(String, Vec<u8>)>,
}

/// File picker button shared by desktop and mobile.
///
/// Uses a hidden `<input type="file">`; clicking the label opens the system picker.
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
