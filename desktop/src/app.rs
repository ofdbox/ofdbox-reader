use dioxus::prelude::*;
use ofdbox_reader_ui::{
    FloatingPanel, PageStage, PasswordDialog, ReaderHandle, ReaderStyles, ReaderToolbar,
    SettingsDialog, SidePanelBody, SidePanelButton, SidePanelKind, ThumbnailOptions, use_reader,
};

/// Tile URL prefix.
///
/// wry on Windows only intercepts custom protocols rewritten as `http(s)://<scheme>.localhost`;
/// a raw `ofdbox://tile/...` page request never reaches the callback. macOS/Linux support
/// native custom protocols, so the default form works there.
#[cfg(target_os = "windows")]
const TILE_BASE: &str = "http://ofdbox.localhost/tile";
#[cfg(not(target_os = "windows"))]
const TILE_BASE: &str = "ofdbox://tile";

const DESKTOP_THUMBNAIL_OPTIONS: ThumbnailOptions = ThumbnailOptions {
    max_dimension: 200,
    max_dpi: 30.0,
};

/// Hand the document to the display core (tile service); fall back to whole-page rendering on failure.
fn install_tiles(reader: &mut ReaderHandle, bytes: &[u8]) {
    match crate::tiles::install(bytes.to_vec()) {
        Ok(_) => {
            reader.set_tile_base(Some(TILE_BASE.to_owned()));
            if let Some(generation) = crate::tiles::set_compact_level((reader.compact_level)()) {
                reader.set_tile_generation(generation);
            } else {
                reader.set_tile_generation(crate::tiles::generation());
            }
        }
        Err(error) => {
            eprintln!(
                "[tile] display core install failed, falling back to whole-page rendering: {error}"
            );
            reader.set_tile_base(None);
        }
    }
}

fn open_loaded_document(mut reader: ReaderHandle, name: String, bytes: Vec<u8>) {
    install_tiles(&mut reader, &bytes);
    reader.open_bytes(name, bytes);
    // Fonts are resolved from the system on demand by the session (see SharedFontProvider):
    // documents with embedded fonts read nothing; missing fonts read only the used files.
    reader.set_tile_generation(crate::tiles::generation());
}

/// Open the file passed on the command line (handy for scripting/automation).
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
            // Display-core install and font injection happen in open_loaded_document;
            // afterwards the webview fetches tiles through the ofdbox:// protocol instead of data URLs.
            open_loaded_document(reader, name, bytes);
            panel.set(Some(SidePanelKind::Thumbnails));
        }
        Err(error) => reader
            .error
            .set(Some(format!("failed to read file: {error}"))),
    }
}

/// Clicking the icon toggles the panel: clicking the same one again collapses it.
fn toggle_panel(mut panel: Signal<Option<SidePanelKind>>, kind: SidePanelKind) {
    if panel() == Some(kind) {
        panel.set(None);
    } else {
        panel.set(Some(kind));
    }
}
/// Desktop layout: left sidebar (title/open/filename + icon buttons + panel), page on the right.
#[component]
pub fn App() -> Element {
    let mut reader = use_reader();
    let mut panel = use_signal(|| Some(SidePanelKind::Thumbnails));

    use_effect(move || {
        let level = (reader.compact_level)();
        if let Some(generation) = crate::tiles::set_compact_level(level) {
            reader.set_tile_generation(generation);
        }
    });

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
                                        reader.error.set(Some(format!("failed to save attachment: {error}")));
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
            SettingsDialog { reader }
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
