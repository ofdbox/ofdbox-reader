//! Floating panel: full-text search, selected text, render diagnostics and cross-page selection check.
//!
//! Outline and attachments live behind sidebar icons; this panel keeps page-related info only.
//!
//! The panel is fixed-position over the reading area and does not take part in the main layout;
//! when closed it leaves a floating button in the bottom-right, badged when diagnostics exist.

use dioxus::prelude::*;

use crate::ReaderHandle;

/// Floating panel props.
#[derive(Props, Clone, PartialEq)]
pub struct FloatingPanelProps {
    /// Reader state.
    pub reader: ReaderHandle,
}

/// Floating launcher and panel in the bottom-right corner.
#[component]
pub fn FloatingPanel(props: FloatingPanelProps) -> Element {
    let reader = props.reader;
    let mut open = use_signal(|| false);
    let diagnostics = (reader.render_diagnostics)();
    let diagnostic_count = diagnostics.len();
    let opened = open();

    rsx! {
        if !opened {
            button {
                class: if diagnostic_count > 0 { "float-launcher has-diagnostics" } else { "float-launcher" },
                title: "搜索与诊断",
                onclick: move |_| open.set(true),
                svg {
                    width: "15",
                    height: "15",
                    view_box: "0 0 24 24",
                    fill: "none",
                    stroke: "currentColor",
                    stroke_width: "1.8",
                    circle { cx: "11", cy: "11", r: "6" }
                    line { x1: "20", y1: "20", x2: "15.6", y2: "15.6" }
                }
                span { "搜索与诊断" }
                if diagnostic_count > 0 {
                    span { class: "float-badge", "{diagnostic_count}" }
                }
            }
        } else {
            aside { class: "floating-panel",
                header { class: "floating-header",
                    span { "搜索与诊断" }
                    button {
                        class: "panel-close",
                        title: "收起",
                        onclick: move |_| open.set(false),
                        "×"
                    }
                }
                div { class: "floating-body",
                    SearchSection { reader }
                    SelectionSection { reader }
                    DiagnosticsSection { diagnostics }
                    SelectionDebugSection { reader }
                }
            }
        }
    }
}

/// Text selected by dragging; the section is hidden when nothing is selected.
#[component]
fn SelectionSection(reader: ReaderHandle) -> Element {
    let selected = (reader.selected_text)();
    let Some(text) = selected else {
        return rsx! {};
    };
    if text.trim().is_empty() {
        return rsx! {};
    }
    let count = text.chars().count();
    let copy_text = text.clone();

    rsx! {
        section { class: "float-section",
            div { class: "float-section-title",
                "选中文本"
                span { class: "float-badge neutral", "{count}" }
            }
            pre { class: "float-pre", "{text}" }
            div { class: "float-row",
                button {
                    onclick: move |_| {
                        let content = copy_text.clone();
                        spawn(async move {
                            let js = format!(
                                "navigator.clipboard.writeText({})",
                                js_literal(&content)
                            );
                            let _ = document::eval(&js).await;
                        });
                    },
                    "复制"
                }
                button {
                    onclick: move |_| {
                        let mut reader = reader;
                        reader.selected_text.set(None);
                        reader.selection_rects.set(Vec::new());
                    },
                    "清除"
                }
            }
        }
    }
}

/// Turn a string into a double-quoted literal embeddable in JS.
fn js_literal(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// Cross-page full-text search.
#[component]
fn SearchSection(reader: ReaderHandle) -> Element {
    let query = (reader.search_query)();
    let results = (reader.search_results)();
    let search_error = (reader.search_error)();
    let result_count = results.len();

    rsx! {
        section { class: "float-section",
            div { class: "float-section-title", "全文搜索" }
            div { class: "float-row",
                input {
                    class: "float-input",
                    r#type: "text",
                    placeholder: "搜索词",
                    value: "{query}",
                    oninput: move |event| {
                        let mut reader = reader;
                        reader.search_query.set(event.value());
                    },
                }
                button {
                    onclick: move |_| {
                        let mut reader = reader;
                        reader.run_search();
                    },
                    "搜索"
                }
            }
            if let Some(error) = search_error {
                div { class: "float-error", "{error}" }
            }
            if result_count > 0 {
                div { class: "float-hint", "共 {result_count} 处" }
                ul { class: "hit-list",
                    for (index, hit) in results.iter().enumerate().take(50) {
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
                                        class: "hit-item",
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
        }
    }
}

/// Render diagnostics of the current page.
#[component]
fn DiagnosticsSection(diagnostics: Vec<String>) -> Element {
    let count = diagnostics.len();

    rsx! {
        section { class: "float-section",
            div { class: "float-section-title",
                "本页渲染诊断"
                if count > 0 {
                    span { class: "float-badge", "{count}" }
                }
            }
            if count == 0 {
                div { class: "float-hint", "未发现渲染问题" }
            } else {
                ul { class: "diag-list",
                    for (index, message) in diagnostics.iter().enumerate() {
                        li { key: "{index}", class: "diag-item", "{message}" }
                    }
                }
            }
        }
    }
}

/// Cross-page selection check section (debug builds).
#[cfg(debug_assertions)]
#[component]
fn SelectionDebugSection(reader: ReaderHandle) -> Element {
    let start_page = (reader.selection_start_page)();
    let start_char = (reader.selection_start_char)();
    let end_page = (reader.selection_end_page)();
    let end_char = (reader.selection_end_char)();
    let selection_error = (reader.selection_error)();
    let selected_text = (reader.selection_result)();

    rsx! {
        section { class: "float-section",
            div { class: "float-section-title", "跨页选择（调试）" }
            div { class: "float-grid",
                label { "起始页"
                    input {
                        class: "float-input",
                        r#type: "number",
                        min: "1",
                        value: "{start_page}",
                        oninput: move |event| {
                            let mut reader = reader;
                            reader.selection_start_page.set(event.value());
                        },
                    }
                }
                label { "起始字"
                    input {
                        class: "float-input",
                        r#type: "number",
                        min: "0",
                        value: "{start_char}",
                        oninput: move |event| {
                            let mut reader = reader;
                            reader.selection_start_char.set(event.value());
                        },
                    }
                }
                label { "结束页"
                    input {
                        class: "float-input",
                        r#type: "number",
                        min: "1",
                        value: "{end_page}",
                        oninput: move |event| {
                            let mut reader = reader;
                            reader.selection_end_page.set(event.value());
                        },
                    }
                }
                label { "结束字"
                    input {
                        class: "float-input",
                        r#type: "number",
                        min: "0",
                        value: "{end_char}",
                        oninput: move |event| {
                            let mut reader = reader;
                            reader.selection_end_char.set(event.value());
                        },
                    }
                }
            }
            button {
                onclick: move |_| {
                    let mut reader = reader;
                    reader.run_selection();
                },
                "执行跨页选择"
            }
            if let Some(error) = selection_error {
                div { class: "float-error", "{error}" }
            }
            if let Some(text) = selected_text {
                pre { class: "float-pre", "{text}" }
            }
        }
    }
}

/// Release builds omit the cross-page selection section.
#[cfg(not(debug_assertions))]
#[component]
fn SelectionDebugSection(reader: ReaderHandle) -> Element {
    let _ = reader;
    rsx! {}
}
