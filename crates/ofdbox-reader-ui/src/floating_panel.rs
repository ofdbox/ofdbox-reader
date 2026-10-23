//! 浮动面板：全文搜索、大纲、附件、渲染诊断与跨页选择验证。
//!
//! 面板以固定定位覆盖在阅读区之上，不参与主框架布局；关闭时只留右下角的
//! 悬浮入口按钮，有渲染诊断时在入口上显示数量角标。

use dioxus::prelude::*;

use ofdbox_reader_core::OutlineItem;

use crate::ReaderHandle;

/// 浮动面板 props。
#[derive(Props, Clone, PartialEq)]
pub struct FloatingPanelProps {
    /// 阅读器状态。
    pub reader: ReaderHandle,
    /// 保存附件；由入口层决定落盘方式（桌面另存为、Web 触发下载）。
    pub on_save_attachment: EventHandler<(String, Vec<u8>)>,
}

/// 右下角浮动入口与面板。
#[component]
pub fn FloatingPanel(props: FloatingPanelProps) -> Element {
    let reader = props.reader;
    let on_save_attachment = props.on_save_attachment;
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
                    OutlineSection { reader }
                    AttachmentSection { reader, on_save: on_save_attachment }
                    DiagnosticsSection { diagnostics }
                    SelectionDebugSection { reader }
                }
            }
        }
    }
}

/// 附件列表；没有附件时不显示这一节。
#[component]
fn AttachmentSection(reader: ReaderHandle, on_save: EventHandler<(String, Vec<u8>)>) -> Element {
    let attachments = (reader.attachments)();
    if attachments.is_empty() {
        return rsx! {};
    }
    let mut error = use_signal(|| None::<String>);

    rsx! {
        section { class: "float-section",
            div { class: "float-section-title",
                "附件"
                span { class: "float-badge neutral", "{attachments.len()}" }
            }
            if let Some(message) = error() {
                div { class: "float-error", "{message}" }
            }
            ul { class: "attach-list",
                for (index, attachment) in attachments.iter().enumerate() {
                    {
                        let id = attachment.id;
                        let name = attachment.name.clone();
                        let format = attachment.format.clone().unwrap_or_default();
                        let size = format_size(attachment.size);
                        rsx! {
                            li { key: "{index}", class: "attach-item",
                                span { class: "attach-name", title: "{name}", "{name}" }
                                span { class: "attach-meta", "{format} {size}" }
                                button {
                                    class: "attach-save",
                                    onclick: move |_| {
                                        let mut reader = reader;
                                        match reader.attachment_bytes(id) {
                                            Ok(bytes) => {
                                                on_save.call((name.clone(), bytes));
                                                error.set(None);
                                            }
                                            Err(message) => error.set(Some(message)),
                                        }
                                    },
                                    "保存"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// 按字节数格式化附件大小。
fn format_size(size: u64) -> String {
    if size == 0 {
        "大小未知".to_owned()
    } else if size < 1024 {
        format!("{size} B")
    } else if size < 1024 * 1024 {
        format!("{:.1} KB", size as f64 / 1024.0)
    } else {
        format!("{:.1} MB", size as f64 / (1024.0 * 1024.0))
    }
}

/// 拖拽选中的文本；没有选中时不显示这一节。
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

/// 把字符串转成可嵌入 JS 的双引号字面量。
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

/// 文档大纲；没有大纲时不显示这一节。
#[component]
fn OutlineSection(reader: ReaderHandle) -> Element {
    let outline = (reader.outline)();
    if outline.is_empty() {
        return rsx! {};
    }
    let current = (reader.current_page)();

    rsx! {
        section { class: "float-section",
            div { class: "float-section-title", "大纲" }
            { outline_nodes(&outline, reader, current, 0) }
        }
    }
}

/// 递归渲染大纲树。
fn outline_nodes(
    items: &[OutlineItem],
    reader: ReaderHandle,
    current: usize,
    depth: usize,
) -> Element {
    rsx! {
        ul { class: if depth == 0 { "outline-list" } else { "outline-list nested" },
            for (index, item) in items.iter().enumerate() {
                {
                    let page = item.destination.page;
                    let title = item.title.clone();
                    let children = item.children.clone();
                    rsx! {
                        li { key: "{index}",
                            button {
                                class: if page == current { "outline-item active" } else { "outline-item" },
                                onclick: move |_| {
                                    let mut reader = reader;
                                    reader.jump_to_page(page);
                                },
                                span { class: "outline-title", "{title}" }
                                span { class: "outline-page", "{page + 1}" }
                            }
                            if !children.is_empty() {
                                { outline_nodes(&children, reader, current, depth + 1) }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// 跨页全文搜索。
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

/// 当前页渲染诊断列表。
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

/// 调试构建中的跨页选择验证区。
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

/// release 构建不渲染跨页选择验证区。
#[cfg(not(debug_assertions))]
#[component]
fn SelectionDebugSection(reader: ReaderHandle) -> Element {
    let _ = reader;
    rsx! {}
}
