use std::collections::HashSet;

use dioxus::prelude::*;
use ofdbox_reader_ui::{
    DisplayMode, FloatingPanel, FontMatchPolicy, PageStage, PasswordDialog, ReaderHandle,
    ReaderStyles, SidePanelBody, SidePanelButton, SidePanelKind, ThumbnailOptions, use_reader,
};

const DESKTOP_THUMBNAIL_OPTIONS: ThumbnailOptions = ThumbnailOptions {
    max_dimension: 200,
    max_dpi: 30.0,
};

fn system_fonts_for(
    names: &[String],
    policy: &FontMatchPolicy,
) -> (Vec<(String, Vec<u8>)>, Option<Vec<u8>>) {
    let wanted = policy.wanted_keys(names);
    if wanted.is_empty() {
        return (Vec::new(), None);
    }

    let mut database = fontdb::Database::new();
    database.load_system_fonts();

    let mut faces: Vec<_> = database
        .faces()
        .filter(|face| {
            face.families
                .iter()
                .any(|(family, _)| wanted.contains(&FontMatchPolicy::normalize(family)))
                || wanted.contains(&FontMatchPolicy::normalize(&face.post_script_name))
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
            .map(|(family, _)| FontMatchPolicy::normalize(family))
            .unwrap_or_else(|| FontMatchPolicy::normalize(&face.post_script_name));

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

    let fallback = select_fallback(&fonts, policy).or_else(|| find_system_fallback(&database, policy));

    // 文档声明的字体在系统里一个都匹配不到（例如 macOS/Linux 上没有 SimSun）时，
    // 把兜底字体同时注册成这些名字的别名，避免 CJK 文本整段消失。
    if let Some(bytes) = &fallback {
        for name in names {
            let key = FontMatchPolicy::normalize(name);
            if key.is_empty() {
                continue;
            }
            let matched = policy.candidate_keys(&key).iter().any(|candidate| {
                fonts.iter().any(|(labels, _)| {
                    labels
                        .split('\n')
                        .map(FontMatchPolicy::normalize)
                        .any(|label| label == *candidate)
                })
            });
            if !matched {
                fonts.push((name.clone(), bytes.clone()));
            }
        }
    }

    (fonts, fallback)
}

/// 从整个系统字体库里按最终兜底列表找一个能用的字体文件。
fn find_system_fallback(
    database: &fontdb::Database,
    policy: &FontMatchPolicy,
) -> Option<Vec<u8>> {
    fn bytes_of(face: &fontdb::FaceInfo) -> Option<Vec<u8>> {
        let path = match &face.source {
            fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => path,
            fontdb::Source::Binary(_) => return None,
        };
        std::fs::read(path).ok()
    }

    for candidate in &policy.final_fallback {
        let key = FontMatchPolicy::normalize(candidate);
        for face in database.faces() {
            let matched = face
                .families
                .iter()
                .any(|(family, _)| FontMatchPolicy::normalize(family) == key)
                || FontMatchPolicy::normalize(&face.post_script_name) == key;
            if matched
                && let Some(bytes) = bytes_of(face)
            {
                return Some(bytes);
            }
        }
    }

    // 最终兜底列表也没有：按常见 CJK 字体族关键字再兜一次。
    const CJK_HINTS: &[&str] = &[
        "notosans",
        "pingfang",
        "microsoftyahei",
        "simsun",
        "sourcehans",
        "wenquanyi",
        "droidsansfallback",
        "unifont",
        "arialunicodems",
        "stheiti",
        "hiraginosansgb",
    ];
    for face in database.faces() {
        let family = face
            .families
            .first()
            .map(|(family, _)| FontMatchPolicy::normalize(family))
            .unwrap_or_default();
        if family.is_empty() {
            continue;
        }
        if CJK_HINTS.iter().any(|hint| family.contains(hint))
            && let Some(bytes) = bytes_of(face)
        {
            return Some(bytes);
        }
    }

    None
}

fn select_fallback(fonts: &[(String, Vec<u8>)], policy: &FontMatchPolicy) -> Option<Vec<u8>> {
    for candidate in &policy.final_fallback {
        let key = FontMatchPolicy::normalize(candidate);

        for (labels, bytes) in fonts {
            let matched = labels.split('\n').any(|label| {
                let label = FontMatchPolicy::normalize(label);
                !label.is_empty() && (label == key || label.contains(&key) || key.contains(&label))
            });

            if matched {
                return Some(bytes.clone());
            }
        }
    }

    None
}
fn load_system_fonts(reader: &mut ReaderHandle, names: Vec<String>) {
    let policy = reader.font_policy();
    let (fonts, fallback) = system_fonts_for(&names, &policy);

    eprintln!(
        "[font] 文档字体={names:?} 注入 {} 个条目，fallback={}",
        fonts.len(),
        fallback.is_some()
    );
    if !fonts.is_empty() || fallback.is_some() {
        reader.load_local_fonts_with_fallback(fonts, fallback);
        eprintln!(
            "[font] 注入并重新渲染后 missing_fonts={}",
            reader.has_missing_fonts()
        );
    }
}

fn open_loaded_document(mut reader: ReaderHandle, name: String, bytes: Vec<u8>) {
    reader.open_bytes(name, bytes);
    let names = reader.font_names();
    // 即使 missing_fonts 标记为 false，也尝试一次系统字体：部分文档的字体
    // 缺失不会产生诊断，但会表现为整段文字不显示。
    if reader.has_missing_fonts() || !names.is_empty() {
        load_system_fonts(&mut reader, names);
    }
}

/// 启动参数里带文件时直接打开（便于命令行/自动化使用）。
fn open_initial_document(mut reader: ReaderHandle) {
    let Some(path) = std::env::args().skip(1).find(|arg| !arg.starts_with("--")) else {
        return;
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return;
    };
    let name = std::path::Path::new(&path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("未命名文档")
        .to_owned();
    if let Err(error) = crate::tiles::install(bytes.clone()) {
        eprintln!("[font] 显示核心装载失败: {error}");
    }
    open_loaded_document(reader, name, bytes);
}

fn pick_and_open(mut reader: ReaderHandle, mut panel: Signal<Option<SidePanelKind>>) {
    let desktop = dioxus::desktop::window();
    let parent = desktop.window.clone();

    let path = rfd::FileDialog::new()
        .set_title("打开文档")
        .add_filter("OFD / PDF", &["ofd", "pdf"])
        .set_parent(&*parent)
        .pick_file();

    let Some(path) = path else {
        return;
    };

    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("未命名文档")
        .to_owned();

    match std::fs::read(&path) {
        Ok(bytes) => {
            // 同时喂给 tile 服务：webview 可通过 ofdbox:// 协议按需取图，
            // 不再走 base64 data URL（M4 过渡方案）。
            if let Err(error) = crate::tiles::install(bytes.clone()) {
                eprintln!("显示核心装载失败: {error}");
            }
            open_loaded_document(reader, name, bytes);
            panel.set(Some(SidePanelKind::Thumbnails));
        }
        Err(error) => reader.error.set(Some(format!("读取文件失败: {error}"))),
    }
}

/// 点击图标：同一种面板再次点击时收起。
fn toggle_panel(mut panel: Signal<Option<SidePanelKind>>, kind: SidePanelKind) {
    if panel() == Some(kind) {
        panel.set(None);
    } else {
        panel.set(Some(kind));
    }
}
/// 桌面版布局：左侧栏（标题/打开/文件名 + 图标按钮 + panel），右侧页面。
#[component]
pub fn App() -> Element {
    let mut reader = use_reader();
    let mut panel = use_signal(|| Some(SidePanelKind::Thumbnails));

    use_hook(move || {
        let mut reader = reader;
        reader.set_thumbnail_options(DESKTOP_THUMBNAIL_OPTIONS);
        open_initial_document(reader);
    });

    let count = (reader.page_count)();
    let zoom = (reader.zoom)();
    let display_mode = (reader.mode)();
    let current = (reader.current_page)();
    let file_name = (reader.file_name)();
    let error = (reader.error)();
    let loading = (reader.loading)();
    let url = (reader.page_url)();
    let password_required = (reader.password_pending)().is_some();
    let password_error = (reader.password_error)();

    rsx! {
        ReaderStyles {}
        div { class: "reader desktop",
            aside { class: if panel().is_some() { "sidebar" } else { "sidebar collapsed" },
                div { class: "sidebar-header",
                    div { class: "brand", "OFDBox" }
                    if panel().is_some() {
                        button {
                            class: "open-file",
                            onclick: move |_| pick_and_open(reader, panel),
                            "打开文档"
                        }
                        if let Some(name) = file_name.clone() {
                            div { class: "file-name", title: "{name}", "{name}" }
                        }
                    } else {
                        button {
                            class: "open-plus",
                            title: "打开文档",
                            onclick: move |_| pick_and_open(reader, panel),
                            "+"
                        }
                    }
                }
                div { class: "sidebar-body",
                    div { class: "tool-rail",
                        SidePanelButton {
                            kind: SidePanelKind::Thumbnails,
                            active: panel() == Some(SidePanelKind::Thumbnails),
                            on_click: move |_| toggle_panel(panel, SidePanelKind::Thumbnails),
                        }
                        SidePanelButton {
                            kind: SidePanelKind::Outline,
                            active: panel() == Some(SidePanelKind::Outline),
                            on_click: move |_| toggle_panel(panel, SidePanelKind::Outline),
                        }
                        SidePanelButton {
                            kind: SidePanelKind::Attachments,
                            active: panel() == Some(SidePanelKind::Attachments),
                            on_click: move |_| toggle_panel(panel, SidePanelKind::Attachments),
                        }
                    }
                    if let Some(kind) = panel() {
                        section { class: "function-panel",
                            div { class: "panel-header",
                                span { "{kind.title()}" }
                                button {
                                    class: "panel-close",
                                    title: "关闭",
                                    onclick: move |_| panel.set(None),
                                    "×"
                                }
                            }
                            SidePanelBody {
                                kind,
                                reader,
                                on_save_attachment: move |(name, bytes): (String, Vec<u8>)| {
                                    let Some(path) = rfd::FileDialog::new()
                                        .set_file_name(&name)
                                        .save_file()
                                    else {
                                        return;
                                    };
                                    if let Err(error) = std::fs::write(&path, &bytes) {
                                        let mut reader = reader;
                                        reader.error.set(Some(format!("保存附件失败: {error}")));
                                    }
                                },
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
                    span { class: "toolbar-sep" }
                    for (mode, label) in [
                        (DisplayMode::ActualSize, "1:1 实际大小"),
                        (DisplayMode::FitWidth, "↔ 自适应宽度"),
                        (DisplayMode::FitHeight, "↕ 自适应高度"),
                        (DisplayMode::FitPage, "⤢ 自适应页面"),
                    ] {
                        button {
                            class: if display_mode == mode { "toolbar-mode active" } else { "toolbar-mode" },
                            disabled: count == 0,
                            onclick: move |_| reader.set_mode(mode),
                            "{label}"
                        }
                    }
                    span { class: "toolbar-sep" }
                    button {
                        disabled: count == 0,
                        onclick: move |_| reader.zoom_out(),
                        "－"
                    }
                    span { class: "page-indicator", "{(zoom * 100.0).round() as i64}%" }
                    button {
                        disabled: count == 0,
                        onclick: move |_| reader.zoom_in(),
                        "＋"
                    }
                    button {
                        disabled: count == 0,
                        onclick: move |_| reader.toggle_continuous(),
                        if (reader.continuous)() { "单页视图" } else { "连续滚动" }
                    }
                }
                PageStage {
                    reader,
                    url,
                    loading,
                    error,
                    empty: count == 0,
                    on_retry: move |_| {
                        let mut reader = reader;
                        reader.refresh();
                    },
                }
            }
            FloatingPanel { reader }
            if password_required {
                PasswordDialog {
                    message: password_error,
                    on_submit: move |password| reader.submit_password(password),
                    on_cancel: move |_| reader.cancel_password(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmatched_document_font_gets_fallback_alias() {
        let policy = FontMatchPolicy::default();
        let names = vec!["NoSuchCJKFontXYZ".to_owned()];
        let (fonts, fallback) = system_fonts_for(&names, &policy);
        let Some(_fallback) = fallback else {
            // CI/无字体环境：跳过。
            return;
        };
        assert!(
            fonts
                .iter()
                .any(|(label, _)| label == "NoSuchCJKFontXYZ"),
            "兜底字体应注册成文档字体名的别名: {fonts:?}"
        );
    }

    #[test]
    fn known_cjk_font_is_matched_from_document_names() {
        let policy = FontMatchPolicy::default();
        let names = vec!["SimSun".to_owned()];
        let (fonts, _fallback) = system_fonts_for(&names, &policy);
        if fonts.is_empty() {
            return; // 无 SimSun 的机器跳过
        }
        assert!(
            fonts.iter().any(|(label, _)| {
                label
                    .split('\n')
                    .any(|name| FontMatchPolicy::normalize(name).contains("simsun"))
            }),
            "应匹配到 SimSun: {fonts:?}"
        );
    }
}
