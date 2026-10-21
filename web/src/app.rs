use base64::Engine as _;
use dioxus::prelude::*;
use ofdbox_reader_ui::{
    OpenFileButton, PageStage, ReaderHandle, ReaderStyles, ThumbnailList, ThumbnailOptions,
    use_reader,
};

/// 通过 Local Font Access API 读取本机字体，匹配文档声明的字体名后注入渲染器。
fn load_local_fonts(mut reader: ReaderHandle, mut status: Signal<Option<String>>) {
    if !reader.has_document() {
        status.set(Some("请先打开 OFD 文档".to_owned()));
        return;
    }

    let names = reader.font_names();
    if names.is_empty() {
        status.set(Some("文档没有声明可匹配的字体".to_owned()));
        return;
    }

    spawn(async move {
        status.set(Some("正在读取本机字体…".to_owned()));

        let mut eval = document::eval(
            r#"
            const names = await dioxus.recv();

            if (typeof window.queryLocalFonts !== 'function') {
                dioxus.send(-1);
                return;
            }

            const norm = (value) => value.toLowerCase().replace(/[\s_-]/g, '');
            const groups = [
                ['simsun', '宋体', '新宋体', 'nsimsun'],
                ['microsoftyahei', '微软雅黑', 'msyh'],
                ['simhei', '黑体'],
                ['kaiti', '楷体', '楷体_gb2312'],
                ['fangsong', '仿宋', '仿宋_gb2312'],
                ['dengxian', '等线'],
            ];

            const wanted = new Set();
            for (const name of names) {
                const key = norm(name);
                wanted.add(key);
                for (const group of groups) {
                    const normalized = group.map(norm);
                    if (normalized.some((item) => key === item || key.includes(item) || item.includes(key))) {
                        for (const item of normalized) wanted.add(item);
                    }
                }
            }

            let fonts;
            try {
                fonts = await window.queryLocalFonts();
            } catch (error) {
                dioxus.send(-2);
                return;
            }

            const wantedList = [...wanted];
            const matched = [];
            for (const font of fonts) {
                const keys = [font.family, font.fullName, font.postscriptName]
                    .filter(Boolean)
                    .map(norm);

                const isMatch = keys.some((key) =>
                    wanted.has(key) || wantedList.some((want) => key.includes(want) || want.includes(key))
                );
                if (!isMatch) continue;

                const blob = await font.blob();
                const dataUrl = await new Promise((resolve, reject) => {
                    const fileReader = new FileReader();
                    fileReader.onload = () => resolve(fileReader.result);
                    fileReader.onerror = () => reject(fileReader.error);
                    fileReader.readAsDataURL(blob);
                });

                matched.push([font.family, font.fullName, font.postscriptName, dataUrl].join('\n'));
                if (matched.length >= 6) break;
            }

            dioxus.send(matched.length);
            for (const item of matched) {
                dioxus.send(item);
            }
            "#,
        );

        if eval.send(names).is_err() {
            status.set(Some("字体参数发送失败".to_owned()));
            return;
        }

        let count = match eval.recv::<i32>().await {
            Ok(count) => count,
            Err(_) => {
                status.set(Some("读取本机字体失败".to_owned()));
                return;
            }
        };

        match count {
            -1 => {
                status.set(Some("当前浏览器不支持 queryLocalFonts".to_owned()));
                return;
            }
            -2 => {
                status.set(Some("未获得本机字体访问权限".to_owned()));
                return;
            }
            _ => {}
        }

        let mut fonts = Vec::new();
        for _ in 0..count {
            let Ok(payload) = eval.recv::<String>().await else {
                break;
            };

            let mut parts = payload.splitn(4, '\n');
            let family = parts.next().unwrap_or_default();
            let full_name = parts.next().unwrap_or_default();
            let postscript = parts.next().unwrap_or_default();
            let data_url = parts.next().unwrap_or_default();

            let Some((_, encoded)) = data_url.split_once(',') else {
                continue;
            };
            let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
                continue;
            };

            fonts.push((format!("{family}\n{full_name}\n{postscript}"), bytes));
        }

        if fonts.is_empty() {
            status.set(Some("没有匹配到可用的本机字体".to_owned()));
            return;
        }

        let count = fonts.len();
        reader.load_local_fonts(fonts);
        status.set(Some(format!("已加载 {count} 个本机字体")));
    });
}

fn parse_thumbnail_options(search: &str) -> Option<ThumbnailOptions> {
    let mut options = ThumbnailOptions::default();
    let mut found = false;

    for pair in search.trim_start_matches('?').split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };

        match key {
            "thumb_max" | "max_dimension" => {
                if let Ok(value) = value.parse::<u32>() {
                    options.max_dimension = value.clamp(16, 2048);
                    found = true;
                }
            }
            "thumb_dpi" | "max_dpi" => {
                if let Ok(value) = value.parse::<f64>()
                    && value.is_finite()
                {
                    options.max_dpi = value.clamp(1.0, 300.0);
                    found = true;
                }
            }
            _ => {}
        }
    }

    found.then_some(options)
}

/// Web 版布局：与桌面版一致，左侧栏 + 右侧工具栏/页面。
#[component]
pub fn App() -> Element {
    let mut reader = use_reader();
    let mut panel_open = use_signal(|| true);

    use_future(move || async move {
        let mut eval = document::eval("dioxus.send(window.location.search);");
        if let Ok(search) = eval.recv::<String>().await
            && let Some(options) = parse_thumbnail_options(&search)
        {
            let mut reader = reader;
            reader.set_thumbnail_options(options);
        }
    });

    let font_status = use_signal(|| None::<String>);

    let count = (reader.page_count)();
    let current = (reader.current_page)();
    let file_name = (reader.file_name)();
    let error = (reader.error)();
    let loading = (reader.loading)();
    let url = (reader.page_url)();

    rsx! {
        ReaderStyles {}
        div { class: "reader desktop",
            aside { class: if panel_open() { "sidebar" } else { "sidebar collapsed" },
                div { class: "sidebar-header",
                    div { class: "brand", "OFDBox" }
                    if panel_open() {
                        OpenFileButton {
                            label: "打开 OFD",
                            on_load: move |(name, bytes)| {
                                reader.open_bytes(name, bytes);
                                panel_open.set(true);
                            },
                        }
                        if let Some(name) = file_name {
                            div { class: "file-name", title: "{name}", "{name}" }
                        }
                    } else {
                        OpenFileButton {
                            label: "+",
                            on_load: move |(name, bytes)| {
                                reader.open_bytes(name, bytes);
                                panel_open.set(true);
                            },
                        }
                    }
                }
                div { class: "sidebar-body",
                    div { class: "tool-rail",
                        button {
                            class: if panel_open() { "rail-button active" } else { "rail-button" },
                            title: "缩略图",
                            onclick: move |_| panel_open.set(!panel_open()),
                            svg {
                                width: "20",
                                height: "20",
                                view_box: "0 0 24 24",
                                fill: "none",
                                stroke: "currentColor",
                                stroke_width: "1.7",
                                rect { x: "4", y: "4", width: "16", height: "16", rx: "2" }
                                line { x1: "4", y1: "10", x2: "20", y2: "10" }
                                line { x1: "10", y1: "10", x2: "10", y2: "20" }
                            }
                        }
                    }
                    if panel_open() {
                        section { class: "function-panel",
                            div { class: "panel-header",
                                span { "缩略图" }
                                button {
                                    class: "panel-close",
                                    title: "关闭",
                                    onclick: move |_| panel_open.set(false),
                                    "×"
                                }
                            }
                            ThumbnailList {
                                page_count: reader.page_count,
                                current: reader.current_page,
                                thumbnails: reader.thumbnails,
                                on_select: move |index| reader.go_to(index),
                            }
                        }
                    }
                }
            }
            main { class: "main",
                div { class: "toolbar",
                    button {
                        disabled: current == 0,
                        onclick: move |_| reader.step(-1),
                        "上一页"
                    }
                    span { class: "page-indicator", "{current + 1} / {count}" }
                    button {
                        disabled: count == 0 || current + 1 >= count,
                        onclick: move |_| reader.step(1),
                        "下一页"
                    }
                    button {
                        disabled: count == 0,
                        onclick: move |_| load_local_fonts(reader, font_status),
                        "本机字体"
                    }
                    if let Some(status) = font_status() {
                        span { class: "font-status", "{status}" }
                    }
                }
                PageStage { url, loading, error, empty: count == 0 }
            }
        }
    }
}
