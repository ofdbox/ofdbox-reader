use dioxus::prelude::*;
use ofdbox_reader_ui::{
    FloatingPanel, PageStage, PasswordDialog, ReaderHandle, ReaderStyles, ReaderToolbar,
    SidePanelBody, SidePanelButton, SidePanelKind, ThumbnailOptions, use_reader,
};

/// tile URL 前缀。
///
/// wry 在 Windows 上只拦截被改写成 `http(s)://<scheme>.localhost` 的自定义协议
/// 请求，页面里写 `ofdbox://tile/...` 根本不会进入协议回调；macOS/Linux 支持
/// 原生自定义协议，用默认形式即可。
#[cfg(target_os = "windows")]
const TILE_BASE: &str = "http://ofdbox.localhost/tile";
#[cfg(not(target_os = "windows"))]
const TILE_BASE: &str = "ofdbox://tile";

const DESKTOP_THUMBNAIL_OPTIONS: ThumbnailOptions = ThumbnailOptions {
    max_dimension: 200,
    max_dpi: 30.0,
};

/// 把文档交给显示核心（tile 服务）；失败时退回整页渲染。
fn install_tiles(reader: &mut ReaderHandle, bytes: &[u8]) {
    match crate::tiles::install(bytes.to_vec()) {
        Ok(_) => {
            reader.set_tile_base(Some(TILE_BASE.to_owned()));
            reader.set_tile_generation(crate::tiles::generation());
        }
        Err(error) => {
            eprintln!("[tile] 显示核心装载失败，退回整页渲染: {error}");
            reader.set_tile_base(None);
        }
    }
}

fn open_loaded_document(mut reader: ReaderHandle, name: String, bytes: Vec<u8>) {
    install_tiles(&mut reader, &bytes);
    reader.open_bytes(name, bytes);
    // 字体由文档会话按需向系统解析（见 ofdbox-reader-core 的 SharedFontProvider）：
    // 内嵌字体的文档不读任何系统字体，缺字体的文档只读真正用到的那几个文件。
    reader.set_tile_generation(crate::tiles::generation());
}

/// 启动参数里带文件时直接打开（便于命令行/自动化使用）。
fn open_initial_document(reader: ReaderHandle) {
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
    open_loaded_document(reader, name, bytes);
}

fn pick_and_open(mut reader: ReaderHandle, mut panel: Signal<Option<SidePanelKind>>) {
    let desktop = dioxus::desktop::window();
    let parent = desktop.window.clone();

    let path = rfd::FileDialog::new()
        .set_title("打开文档")
        .add_filter("OFD / PDF / DOCX", &["ofd", "pdf", "docx"])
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
            // 显示核心装载、字体注入都在 open_loaded_document 里完成；
            // 之后 webview 通过 ofdbox:// 协议按需取 tile，不再走整页 data URL。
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
                ReaderToolbar { reader }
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
