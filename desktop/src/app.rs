use std::collections::HashSet;

use dioxus::prelude::*;
use ofdbox_reader_ui::{
    PageStage, ReaderHandle, ReaderStyles, ThumbnailList, ThumbnailOptions, use_reader,
};

const DESKTOP_THUMBNAIL_OPTIONS: ThumbnailOptions = ThumbnailOptions {
    max_dimension: 200,
    max_dpi: 30.0,
};

const FONT_ALIASES: &[&[&str]] = &[
    &["simsun", "宋体", "新宋体", "nsimsun"],
    &["microsoftyahei", "微软雅黑", "msyh"],
    &["simhei", "黑体"],
    &["kaiti", "楷体", "楷体gb2312"],
    &["fangsong", "仿宋", "仿宋gb2312"],
    &["dengxian", "等线"],
    &["courier", "couriernew", "couriernewpsmt"],
];

fn normalize_font_name(name: &str) -> String {
    name.chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-' && *ch != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

fn wanted_fonts(names: &[String]) -> HashSet<String> {
    let mut wanted = HashSet::new();

    for name in names {
        let key = normalize_font_name(name);
        wanted.insert(key.clone());

        for group in FONT_ALIASES {
            let normalized: Vec<String> =
                group.iter().map(|item| normalize_font_name(item)).collect();
            if normalized
                .iter()
                .any(|item| item == &key || item.contains(&key) || key.contains(item))
            {
                wanted.extend(normalized);
            }
        }
    }

    wanted
}

fn system_fonts_for(names: &[String]) -> Vec<(String, Vec<u8>)> {
    let wanted = wanted_fonts(names);
    if wanted.is_empty() {
        return Vec::new();
    }

    let mut database = fontdb::Database::new();
    database.load_system_fonts();

    let mut faces: Vec<_> = database
        .faces()
        .filter(|face| {
            face.families
                .iter()
                .any(|(family, _)| wanted.contains(&normalize_font_name(family)))
                || wanted.contains(&normalize_font_name(&face.post_script_name))
        })
        .collect();

    // 同一字体族只取最接近常规体的一张，避免四个字重把名额占满。
    faces.sort_by_key(|face| {
        let style_rank = if face.style == fontdb::Style::Normal {
            0
        } else {
            1
        };
        (style_rank, face.weight.0.abs_diff(400))
    });

    let mut seen_families = HashSet::new();
    let mut fonts = Vec::new();

    for face in faces {
        let family_key = face
            .families
            .first()
            .map(|(family, _)| normalize_font_name(family))
            .unwrap_or_else(|| normalize_font_name(&face.post_script_name));

        if family_key.is_empty() || !seen_families.insert(family_key) {
            continue;
        }

        let path = match &face.source {
            fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => path,
            fontdb::Source::Binary(_) => continue,
        };

        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };

        let label = face
            .families
            .iter()
            .map(|(family, _)| family.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        fonts.push((label, bytes));

        if fonts.len() >= 8 {
            break;
        }
    }

    fonts
}

fn load_system_fonts(reader: &mut ReaderHandle) {
    let names = reader.font_names();
    if names.is_empty() {
        return;
    }

    let fonts = system_fonts_for(&names);
    if !fonts.is_empty() {
        reader.load_local_fonts(fonts);
    }
}

fn pick_and_open(mut reader: ReaderHandle, mut panel_open: Signal<bool>) {
    let desktop = dioxus::desktop::window();
    let parent = desktop.window.clone();

    let path = rfd::FileDialog::new()
        .set_title("打开 OFD")
        .add_filter("OFD 文档", &["ofd"])
        .set_parent(&*parent)
        .pick_file();

    let Some(path) = path else {
        return;
    };

    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("未命名.ofd")
        .to_owned();

    match std::fs::read(&path) {
        Ok(bytes) => {
            reader.open_bytes(name, bytes);
            if reader.has_missing_fonts() {
                load_system_fonts(&mut reader);
            }
            panel_open.set(true);
        }
        Err(error) => reader.error.set(Some(format!("读取文件失败: {error}"))),
    }
}

/// 桌面版布局：左侧栏（标题/打开/文件名 + 功能按钮 + panel），右侧页面。
#[component]
pub fn App() -> Element {
    let mut reader = use_reader();
    let mut panel_open = use_signal(|| true);

    use_hook(move || {
        let mut reader = reader;
        reader.set_thumbnail_options(DESKTOP_THUMBNAIL_OPTIONS);
    });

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
                        button {
                            class: "open-file",
                            onclick: move |_| pick_and_open(reader, panel_open),
                            "打开 OFD"
                        }
                        if let Some(name) = file_name {
                            div { class: "file-name", title: "{name}", "{name}" }
                        }
                    } else {
                        button {
                            class: "open-plus",
                            title: "打开 OFD",
                            onclick: move |_| pick_and_open(reader, panel_open),
                            "+"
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
                }
                PageStage { url, loading, error, empty: count == 0 }
            }
        }
    }
}
