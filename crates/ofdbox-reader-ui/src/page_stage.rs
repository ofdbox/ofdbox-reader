use dioxus::prelude::*;

use ofdbox_reader_core::TextPosition;

use crate::ReaderHandle;
use crate::use_reader::page_display_size;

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

/// 连续滚动时两页之间的间距（与 CSS `.page-column` 的 gap 一致）。
const PAGE_GAP: f64 = 16.0;

/// 测量页面区的可用尺寸（去掉内边距），并在窗口尺寸变化时持续更新。
fn measure_stage(mut reader: ReaderHandle) {
    spawn(async move {
        let mut eval = document::eval(
            r#"const stage = document.querySelector('.stage');
if (!stage) { dioxus.send(''); } else {
  const report = () => {
    const style = getComputedStyle(stage);
    const padX = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
    const padY = parseFloat(style.paddingTop) + parseFloat(style.paddingBottom);
    const width = stage.clientWidth - padX;
    const height = stage.clientHeight - padY;
    if (width > 0 && height > 0) dioxus.send(`${width} ${height}`);
  };
  report();
  new ResizeObserver(report).observe(stage);
}"#,
        );
        while let Ok(text) = eval.recv::<String>().await {
            let mut parts = text.split_whitespace();
            let (Some(width), Some(height)) = (parts.next(), parts.next()) else {
                continue;
            };
            if let (Ok(width), Ok(height)) = (width.parse::<f64>(), height.parse::<f64>()) {
                reader.set_stage_size((width, height));
            }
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
    use_hook(move || measure_stage(reader));

    let current = (reader.current_page)();
    let page_size = {
        let (width, height) = (reader.page_size)();
        if width > 0.0 && height > 0.0 {
            (width, height)
        } else {
            (reader.page_sizes)()
                .get(current)
                .copied()
                .unwrap_or((210.0, 297.0))
        }
    };
    let highlights = (reader.selection_rects)();
    let zoom = (reader.zoom)();
    let stage = (reader.stage_size)();
    let continuous = (reader.continuous)();
    let page_urls = (reader.page_urls)();
    let page_sizes = (reader.page_sizes)();

    // 页面区还没测量出来时先用百分比兜底，测到后再切到精确像素。
    let measured = stage.0 > 1.0 && stage.1 > 1.0;
    let display = page_display_size(zoom, page_size);
    let page_style = if measured {
        format!("width:{:.1}px;height:{:.1}px;", display.0, display.1)
    } else {
        "width:100%;".to_owned()
    };
    // 连续视图：每页按自己的尺寸与同一个基准比例计算显示大小。
    let stack_sizes: Vec<(f64, f64)> = page_urls
        .iter()
        .enumerate()
        .map(|(index, _)| {
            let page = page_sizes
                .get(index)
                .copied()
                .filter(|(width, height)| *width > 0.0 && *height > 0.0)
                .unwrap_or((210.0, 297.0));
            page_display_size(zoom, page)
        })
        .collect();

    let to_page = move |x: f64, y: f64| -> Option<(f64, f64)> {
        let (width, height) = display;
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
        div {
            class: "stage",
            onscroll: move |_| {
                if !(reader.continuous)() {
                    return;
                }
                let sizes = (reader.page_sizes)();
                let zoom = (reader.zoom)();
                spawn(async move {
                    let mut eval = document::eval(
                        r#"const stage = document.querySelector('.stage');
    if (!stage) { dioxus.send(''); } else { dioxus.send(`${stage.scrollTop} ${stage.clientHeight}`); }"#,
                    );
                    let Ok(text) = eval.recv::<String>().await else {
                        return;
                    };
                    let mut parts = text.split_whitespace();
                    let (Some(scroll), Some(view)) = (parts.next(), parts.next()) else {
                        return;
                    };
                    let (Ok(scroll), Ok(view)) = (scroll.parse::<f64>(), view.parse::<f64>())
                    else {
                        return;
                    };
                    if view <= 0.0 {
                        return;
                    }
                    // 按每页的实际显示高度累加，找出与视口相交的页（多取一页做预渲染）。
                    let mut y = PAGE_GAP;
                    let mut first = usize::MAX;
                    let mut last = 0_usize;
                    for (index, page) in sizes.iter().enumerate() {
                        let (_, height) = page_display_size(zoom, *page);
                        let top = y;
                        let bottom = y + height;
                        if bottom >= scroll - view && top <= scroll + view * 2.0 {
                            if first == usize::MAX {
                                first = index;
                            }
                            last = index;
                        }
                        y = bottom + PAGE_GAP;
                    }
                    if first != usize::MAX {
                        let mut reader = reader;
                        reader.render_pages(first.saturating_sub(1), last + 1);
                    }
                });
            },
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
            } else if continuous && !page_urls.is_empty() {
                div { class: "page-column",
                    for (index, page_url) in page_urls.iter().enumerate() {
                        {
                            let (width, height) = stack_sizes
                                .get(index)
                                .copied()
                                .unwrap_or((display.0, display.1));
                            let style = format!("width:{width:.1}px;height:{height:.1}px;");
                            rsx! {
                                if let Some(url) = page_url {
                                    div {
                                        class: "page-wrap page-stack",
                                        key: "{index}",
                                        id: "ofd-page-{index}",
                                        style: "{style}",
                                        img {
                                            class: "page",
                                            src: "{url}",
                                            alt: "document page",
                                            draggable: "false",
                                            onpointerdown: move |_| {
                                                let mut reader = reader;
                                                if (reader.current_page)() != index {
                                                    reader.go_to(index);
                                                }
                                            },
                                        }
                                    }
                                } else {
                                    // 还没渲染的页：按同一比例占位，滚动时再懒加载。
                                    div {
                                        key: "{index}",
                                        id: "ofd-page-{index}",
                                        class: "page-placeholder",
                                        style: "{style}",
                                    }
                                }
                            }
                        }
                    }
                }
            } else if let Some(url) = url {
                div { class: "page-wrap",
                    style: "{page_style}",
                    img {
                        class: "page",
                        src: "{url}",
                        alt: "document page",
                        draggable: "false",
                        onpointerdown: move |event| {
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
                            let mut reader = reader;
                            let (width, height) = display;
                            // 拖出图片上下边界：翻到相邻页并继续选择（跨页拖拽）。
                            if (point.y < 0.0 || point.y > height) && width > 0.0 {
                                let index = (reader.current_page)();
                                let count = (reader.page_count)();
                                let target = if point.y < 0.0 {
                                    index.checked_sub(1)
                                } else if index + 1 < count {
                                    Some(index + 1)
                                } else {
                                    None
                                };
                                if let Some(target) = target {
                                    reader.go_to(target);
                                    let (page_width, page_height) = (reader.page_size)();
                                    let x = (point.x / width * page_width)
                                        .clamp(0.0, (page_width - 0.1).max(0.0));
                                    let y = if point.y < 0.0 {
                                        (page_height - 1.0).max(0.0)
                                    } else {
                                        0.0
                                    };
                                    if let Ok(Some(focus)) = reader.hit_test(target, x, y) {
                                        let next = Drag { focus, ..state };
                                        drag.set(Some(next));
                                        if let Ok(text) =
                                            reader.selection_text_between(next.anchor, next.focus)
                                        {
                                            reader.selected_text.set(Some(text));
                                        }
                                        if let Ok(pages) =
                                            reader.selection_rects_between(next.anchor, next.focus)
                                        {
                                            let rects = pages
                                                .into_iter()
                                                .find(|(page, _)| *page == target)
                                                .map(|(_, rects)| rects)
                                                .unwrap_or_default();
                                            reader.selection_rects.set(rects);
                                        }
                                    }
                                    return;
                                }
                            }
                            // 靠近视口上下边缘时自动滚动页面容器。
                            if point.y < 24.0 || point.y > height - 24.0 {
                                let dy = if point.y < 24.0 { -80.0 } else { 80.0 };
                                spawn(async move {
                                    let _ = document::eval(&format!(
                                        "const el = document.querySelector('.stage'); if (el) el.scrollTop += {dy};"
                                    ))
                                    .await;
                                });
                            }
                            let Some((x, y)) = to_page(point.x, point.y) else {
                                return;
                            };
                            let page = (reader.current_page)();
                            let Ok(Some(focus)) = reader.hit_test(page, x, y) else {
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
