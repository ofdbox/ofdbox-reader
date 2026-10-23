use dioxus::prelude::*;

use ofdbox_reader_core::TextPosition;

use crate::ReaderHandle;

/// 页面显示区域的 props。
#[derive(Props, Clone, PartialEq)]
pub struct PageStageProps {
    /// 阅读器状态，用于命中测试与选择。
    pub reader: ReaderHandle,
    /// 当前页图片（data URL）。
    pub url: Option<String>,
    /// 是否正在渲染。
    pub loading: bool,
    /// 错误文本。
    pub error: Option<String>,
    /// 是否显示空状态。
    pub empty: bool,
    /// 错误状态下的重试动作。
    #[props(default)]
    pub on_retry: Option<EventHandler<()>>,
}

/// 拖拽选择状态：锚点与当前焦点。
#[derive(Clone, Copy, PartialEq)]
struct Drag {
    anchor: TextPosition,
    focus: TextPosition,
}

/// 测量页面图片在视口中的 CSS 尺寸。
fn measure_image(mut image_size: Signal<Option<(f64, f64)>>) {
    spawn(async move {
        let mut eval = document::eval(
            r#"const img = document.querySelector('.stage img.page');
if (!img) { dioxus.send(''); } else {
  const rect = img.getBoundingClientRect();
  dioxus.send(`${rect.width} ${rect.height}`);
}"#,
        );
        let Ok(text) = eval.recv::<String>().await else {
            return;
        };
        let mut parts = text.split_whitespace();
        let (Some(width), Some(height)) = (parts.next(), parts.next()) else {
            return;
        };
        if let (Ok(width), Ok(height)) = (width.parse::<f64>(), height.parse::<f64>())
            && width > 0.0
            && height > 0.0
        {
            image_size.set(Some((width, height)));
        }
    });
}

/// 桌面端和移动端共用的页面显示区域。
#[component]
pub fn PageStage(props: PageStageProps) -> Element {
    let PageStageProps {
        reader,
        url,
        loading,
        error,
        empty,
        on_retry,
    } = props;

    let mut drag = use_signal(|| None::<Drag>);
    // 图片在视口中的 CSS 尺寸，用于把指针位置换算成页面坐标。
    let image_size = use_signal(|| None::<(f64, f64)>);
    let page_size = (reader.page_size)();
    let highlights = (reader.selection_rects)();
    let current = (reader.current_page)();

    let to_page = move |x: f64, y: f64| -> Option<(f64, f64)> {
        let (width, height) = image_size()?;
        let (page_width, page_height) = page_size;
        if width <= 0.0 || height <= 0.0 || page_width <= 0.0 || page_height <= 0.0 {
            return None;
        }
        Some((x / width * page_width, y / height * page_height))
    };

    let update_selection = move |state: Drag| {
        let mut reader = reader;
        if let Ok(text) = reader.selection_text_between(state.anchor, state.focus) {
            reader.selected_text.set(Some(text));
        }
        if let Ok(pages) = reader.selection_rects_between(state.anchor, state.focus) {
            let rects = pages
                .into_iter()
                .find(|(page, _)| *page == current)
                .map(|(_, rects)| rects)
                .unwrap_or_default();
            reader.selection_rects.set(rects);
        }
    };

    rsx! {
        div { class: "stage",
            if let Some(error) = error {
                div { class: "stage-card",
                    div { class: "stage-card-title", "这一页没能显示" }
                    div { class: "stage-card-message", "{error}" }
                    div { class: "stage-card-actions",
                        if let Some(retry) = on_retry {
                            button {
                                class: "stage-card-primary",
                                onclick: move |_| retry.call(()),
                                "重试"
                            }
                        }
                        button {
                            onclick: move |_| {
                                let mut reader = reader;
                                reader.error.set(None);
                            },
                            "关闭提示"
                        }
                    }
                }
            } else if loading {
                div { class: "stage-message", "正在渲染…" }
            } else if let Some(url) = url {
                div { class: "page-wrap",
                    img {
                        class: "page",
                        src: "{url}",
                        alt: "document page",
                        draggable: "false",
                        onpointerdown: move |event| {
                            if image_size().is_none() {
                                measure_image(image_size);
                            }
                            let point = event.data.element_coordinates();
                            let Some((x, y)) = to_page(point.x, point.y) else {
                                return;
                            };
                            let mut reader = reader;
                            if let Ok(Some(position)) = reader.hit_test(current, x, y) {
                                let state = Drag {
                                    anchor: position,
                                    focus: position,
                                };
                                drag.set(Some(state));
                                update_selection(state);
                            }
                        },
                        onpointermove: move |event| {
                            let Some(state) = drag() else {
                                return;
                            };
                            let point = event.data.element_coordinates();
                            let Some((x, y)) = to_page(point.x, point.y) else {
                                return;
                            };
                            let mut reader = reader;
                            let Ok(Some(focus)) = reader.hit_test(current, x, y) else {
                                return;
                            };
                            let next = Drag { focus, ..state };
                            drag.set(Some(next));
                            update_selection(next);
                        },
                        onpointerup: move |_| drag.set(None),
                        onpointerleave: move |_| drag.set(None),
                    }
                    if !highlights.is_empty() && page_size.0 > 0.0 && page_size.1 > 0.0 {
                        div { class: "page-highlights",
                            for (index, rect) in highlights.iter().enumerate() {
                                {
                                    let left = rect.x / page_size.0 * 100.0;
                                    let top = rect.y / page_size.1 * 100.0;
                                    let width = rect.width / page_size.0 * 100.0;
                                    let height = rect.height / page_size.1 * 100.0;
                                    rsx! {
                                        div {
                                            key: "{index}",
                                            class: "page-highlight",
                                            style: "left:{left}%;top:{top}%;width:{width}%;height:{height}%;",
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else if empty {
                div { class: "stage-message", "打开一个 OFD 或 PDF 文件开始阅读" }
            }
        }
    }
}
