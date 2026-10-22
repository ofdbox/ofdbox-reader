//! 跨页选择与搜索的交互验证面板。

use dioxus::prelude::*;

use crate::ReaderHandle;

/// 验证面板 props。
#[derive(Props, Clone, PartialEq)]
pub struct VerifyPanelProps {
    /// 阅读器状态。
    pub reader: ReaderHandle,
    /// 打开文件后的统一处理流程（含缺失字体加载）。
    pub on_open: EventHandler<(String, Vec<u8>)>,
}

/// 在侧栏中提供搜索和跨页选择操作。
#[component]
pub fn VerifyPanel(props: VerifyPanelProps) -> Element {
    let reader = props.reader;
    let on_open = props.on_open;
    let query = (reader.search_query)();
    let results = (reader.search_results)();
    let search_error = (reader.search_error)();
    let start_page = (reader.selection_start_page)();
    let start_char = (reader.selection_start_char)();
    let end_page = (reader.selection_end_page)();
    let end_char = (reader.selection_end_char)();
    let selection_error = (reader.selection_error)();
    let selected_text = (reader.selection_result)();
    let result_count = results.len();

    rsx! {
        section {
            style: "margin:12px 10px;padding:10px;border-top:1px solid #d8d8d8;font-size:12px;",
            div {
                style: "font-weight:600;margin-bottom:8px;",
                "跨页验证"
            }
            input {
                r#type: "file",
                accept: ".ofd,.pdf,application/ofd,application/pdf",
                style: "width:100%;margin-bottom:8px;font-size:12px;",
                onchange: move |event| async move {
                    if let Some(file) = event.files().into_iter().next() {
                        let name = file.name();
                        if let Ok(bytes) = file.read_bytes().await {
                            on_open.call((name, bytes.to_vec()));
                        }
                    }
                },
            }
            div {
                style: "display:flex;gap:4px;",
                input {
                    r#type: "text",
                    placeholder: "搜索词",
                    value: "{query}",
                    style: "flex:1;min-width:0;padding:4px 6px;border:1px solid #ccc;border-radius:4px;",
                    oninput: move |event| {
                        let mut reader = reader;
                        reader.search_query.set(event.value());
                    },
                }
                button {
                    style: "padding:4px 8px;border:1px solid #bbb;border-radius:4px;background:#f5f5f5;",
                    onclick: move |_| {
                        let mut reader = reader;
                        reader.run_search();
                    },
                    "搜索"
                }
            }
            if let Some(error) = search_error {
                div { style: "color:#b00020;margin-top:4px;", "{error}" }
            }
            if result_count > 0 {
                div { style: "margin-top:6px;color:#555;", "共 {result_count} 处" }
                ul {
                    style: "max-height:140px;overflow:auto;padding:0;margin:4px 0;list-style:none;",
                    for (index, hit) in results.iter().enumerate().take(30) {
                        {
                            let page = hit.page;
                            let label = format!(
                                "第 {} 页 · 字 {}..{}",
                                page + 1,
                                hit.start_char,
                                hit.end_char
                            );
                            rsx! {
                                li { key: "{index}",
                                    button {
                                        style: "width:100%;text-align:left;padding:3px 4px;border:0;background:transparent;cursor:pointer;",
                                        onclick: move |_| {
                                            let mut reader = reader;
                                            reader.jump_to_page(page);
                                        },
                                        "{label}"
                                    }
                                }
                            }
                        }
                    }
                }
            }
            hr { style: "border:0;border-top:1px solid #eee;margin:10px 0;" }
            div {
                style: "display:grid;grid-template-columns:1fr 1fr;gap:6px;",
                label { "起始页"
                    input {
                        r#type: "number",
                        min: "1",
                        value: "{start_page}",
                        style: "width:100%;padding:3px 4px;border:1px solid #ccc;border-radius:4px;",
                        oninput: move |event| {
                            let mut reader = reader;
                            reader.selection_start_page.set(event.value());
                        },
                    }
                }
                label { "起始字"
                    input {
                        r#type: "number",
                        min: "0",
                        value: "{start_char}",
                        style: "width:100%;padding:3px 4px;border:1px solid #ccc;border-radius:4px;",
                        oninput: move |event| {
                            let mut reader = reader;
                            reader.selection_start_char.set(event.value());
                        },
                    }
                }
                label { "结束页"
                    input {
                        r#type: "number",
                        min: "1",
                        value: "{end_page}",
                        style: "width:100%;padding:3px 4px;border:1px solid #ccc;border-radius:4px;",
                        oninput: move |event| {
                            let mut reader = reader;
                            reader.selection_end_page.set(event.value());
                        },
                    }
                }
                label { "结束字"
                    input {
                        r#type: "number",
                        min: "0",
                        value: "{end_char}",
                        style: "width:100%;padding:3px 4px;border:1px solid #ccc;border-radius:4px;",
                        oninput: move |event| {
                            let mut reader = reader;
                            reader.selection_end_char.set(event.value());
                        },
                    }
                }
            }
            button {
                style: "margin-top:8px;width:100%;padding:5px;border:1px solid #bbb;border-radius:4px;background:#f5f5f5;",
                onclick: move |_| {
                    let mut reader = reader;
                    reader.run_selection();
                },
                "执行跨页选择"
            }
            if let Some(error) = selection_error {
                div { style: "color:#b00020;margin-top:6px;", "{error}" }
            }
            if let Some(text) = selected_text {
                pre {
                    style: "max-height:160px;overflow:auto;white-space:pre-wrap;word-break:break-all;background:#f7f7f7;padding:6px;border-radius:4px;margin-top:6px;",
                    "{text}"
                }
            }
        }
    }
}
