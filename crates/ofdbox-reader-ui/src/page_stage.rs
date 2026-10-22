use dioxus::prelude::*;

/// 页面显示区域的 props。
#[derive(Props, Clone, PartialEq)]
pub struct PageStageProps {
    /// 当前页图片（data URL）。
    pub url: Option<String>,
    /// 是否正在渲染。
    pub loading: bool,
    /// 错误文本。
    pub error: Option<String>,
    /// 是否显示空状态。
    pub empty: bool,
}

/// 桌面端和移动端共用的页面显示区域。
#[component]
pub fn PageStage(props: PageStageProps) -> Element {
    let PageStageProps {
        url,
        loading,
        error,
        empty,
    } = props;

    rsx! {
        div { class: "stage",
            if let Some(error) = error {
                div { class: "stage-message error", "{error}" }
            } else if loading {
                div { class: "stage-message", "正在渲染…" }
            } else if let Some(url) = url {
                img { class: "page", src: "{url}", alt: "document page" }
            } else if empty {
                div { class: "stage-message", "打开一个 OFD 或 PDF 文件开始阅读" }
            }
        }
    }
}
