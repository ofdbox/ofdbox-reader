use base64::Engine as _;
use dioxus::prelude::*;
use ofdbox_reader_ui::{
    FloatingPanel, FontDialog, FontMatchPolicy, OpenFileButton, PageStage, PasswordDialog,
    ReaderHandle, ReaderStyles, ReaderToolbar, SettingsDialog, SidePanelBody, SidePanelButton,
    SidePanelKind, ThumbnailOptions, use_reader,
};
use std::sync::Mutex;

/// Turn a string into a single-quoted literal embeddable in JS.
fn js_string(value: &str) -> String {
    let mut out = String::from("'");
    for ch in value.chars() {
        match ch {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out.push('\'');
    out
}
/// Clicking the icon toggles the panel: clicking the same one again collapses it.
fn toggle_panel(mut panel: Signal<Option<SidePanelKind>>, kind: SidePanelKind) {
    if panel() == Some(kind) {
        panel.set(None);
    } else {
        panel.set(Some(kind));
    }
}
/// Read local fonts through the Local Font Access API, match the document's declared
/// families and inject them into the renderer.
/// When local fonts are unavailable (HTTP, no permission, no match), download built-in fonts.
fn load_local_fonts(
    mut reader: ReaderHandle,
    mut status: Signal<Option<String>>,
    mut prompt: Signal<bool>,
) {
    prompt.set(false);
    reader.set_loading_message(Some("正在加载字体…".to_owned()));

    if !reader.has_document() {
        log::debug!("local fonts: no document open");
        status.set(Some("请先打开 OFD、PDF 或 DOCX 文档".to_owned()));
        reader.finish_loading();
        return;
    }

    let policy = reader.font_policy();
    let names = reader.font_names();
    let document_names = names.clone();
    log::debug!("local fonts: document declares {names:?}");

    // No declared and no missing fonts: skip local fonts (saves memory and time).
    if names.is_empty() && !reader.has_missing_fonts() {
        log::debug!("local fonts: document needs no extra fonts, skipping");
        reader.finish_loading();
        return;
    }

    // Match only the declared family names, avoiding loading every installed font.
    let mut names = names;
    names.sort();
    names.dedup();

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
                dioxus.send(error && error.name ? error.name : 'Error');
                return;
            }

            const wantedList = [...wanted];
            const matched = [];
            // At most 24 MB per font and 48 MB in total: installed CJK fonts are often 10+ MB each.
            const MAX_FONT_BYTES = 24 * 1024 * 1024;
            const MAX_TOTAL_BYTES = 48 * 1024 * 1024;
            let totalBytes = 0;
            for (const font of fonts) {
                const keys = [font.family, font.fullName, font.postscriptName]
                    .filter(Boolean)
                    .map(norm);

                const isMatch = keys.some((key) =>
                    wanted.has(key) || wantedList.some((want) => key.includes(want) || want.includes(key))
                );
                if (!isMatch) continue;

                const blob = await font.blob();
                if (blob.size > MAX_FONT_BYTES) continue;
                if (totalBytes + blob.size > MAX_TOTAL_BYTES) break;
                totalBytes += blob.size;

                // Return a blob URL so Rust can fetch bytes directly and avoid base64 bloat.
                const url = URL.createObjectURL(blob);
                matched.push([font.family, font.fullName, font.postscriptName, url].join('\n'));
                if (matched.length >= 8) break;
            }

            dioxus.send(matched.length);
            for (const item of matched) {
                dioxus.send(item);
            }
            "#,
        );

        if eval.send(names).is_err() {
            log::debug!("local fonts: failed to send font names to JS");
            status.set(Some("字体参数发送失败".to_owned()));
            apply_remote_font(reader, status);
            return;
        }

        let count = match eval.recv::<i32>().await {
            Ok(count) => count,
            Err(_) => {
                status.set(Some("读取本机字体失败".to_owned()));
                apply_remote_font(reader, status);
                return;
            }
        };

        if count == -1 {
            log::debug!("local fonts: queryLocalFonts unsupported (HTTP), using built-in fonts");
            apply_remote_font(reader, status);
            return;
        }

        if count == -2 {
            let error_name = eval.recv::<String>().await.unwrap_or_default();
            let needs_permission =
                matches!(error_name.as_str(), "NotAllowedError" | "SecurityError");
            log::debug!("local fonts: queryLocalFonts failed: {error_name}");
            prompt.set(needs_permission);
            status.set(Some(if needs_permission {
                "需要授权访问本机字体".to_owned()
            } else {
                format!("读取本机字体失败: {error_name}")
            }));
            // Fall back to built-in fonts so text still renders when local fonts are unavailable.
            apply_remote_font(reader, status);
            return;
        }

        log::debug!("local fonts: matched {count} local fonts");

        let mut fonts = Vec::new();
        for _ in 0..count {
            let Ok(payload) = eval.recv::<String>().await else {
                break;
            };

            let mut parts = payload.splitn(4, '\n');
            let family = parts.next().unwrap_or_default();
            let full_name = parts.next().unwrap_or_default();
            let postscript = parts.next().unwrap_or_default();
            let source = parts.next().unwrap_or_default();

            // JS returns a blob URL now (binary transfer, no base64 memory bloat);
            // data URLs are still accepted for compatibility.
            let bytes = if source.starts_with("blob:") {
                let bytes = crate::remote_fonts::fetch_bytes(source).await;
                web_sys::Url::revoke_object_url(source).ok();
                bytes
            } else if let Some((_, encoded)) = source.split_once(',') {
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .ok()
            } else {
                None
            };
            let Some(bytes) = bytes else {
                log::debug!("local fonts: failed to read font data for {family}");
                continue;
            };

            fonts.push((format!("{family}\n{full_name}\n{postscript}"), bytes));
        }

        if fonts.is_empty() {
            log::debug!("local fonts: no matching local font, using built-in fonts");
            prompt.set(false);
            apply_remote_font(reader, status);
            return;
        }

        for (names, bytes) in &fonts {
            log::debug!(
                "local font loaded: {} ({} bytes)",
                names.replace('\n', " / "),
                bytes.len()
            );
        }

        for name in &document_names {
            let key = FontMatchPolicy::normalize(name);
            let resolved = fonts.iter().any(|(labels, _)| {
                labels.split('\n').any(|label| {
                    let label = FontMatchPolicy::normalize(label);
                    !label.is_empty()
                        && (label == key || label.contains(&key) || key.contains(&label))
                })
            });
            if !resolved {
                log::debug!("local fonts: unresolved document font {name}");
            }
        }

        let count = fonts.len();
        let fallback = select_fallback(&fonts, &policy);
        // Font bytes go into Arc so the text session and the web tile core share them.
        let shared: Vec<(String, std::sync::Arc<[u8]>)> = fonts
            .into_iter()
            .map(|(names, bytes)| (names, std::sync::Arc::from(bytes)))
            .collect();
        let fallback: Option<std::sync::Arc<[u8]>> = fallback.map(std::sync::Arc::from);
        reader.load_local_fonts_with_fallback_shared(shared.clone(), fallback.clone());
        ofdbox_reader_ui::web_tiles::set_fonts(shared.clone(), fallback.clone());
        reader.set_tile_generation(ofdbox_reader_ui::web_tiles::generation());
        reader.bump_tile_blobs();
        // DOCX lays out at open time, so late fonts require a reopen that keeps the position.
        if let Some((name, bytes)) = LAST_DOC.lock().expect("last doc").clone()
            && is_docx(&bytes)
        {
            log::debug!("local fonts: reopening DOCX to use local fonts");
            reader.reopen_with_fonts(name, bytes, shared, fallback);
            reader.set_tile_generation(ofdbox_reader_ui::web_tiles::generation());
            reader.bump_tile_blobs();
            log::debug!("local fonts: DOCX reopen done");
        }
        prompt.set(false);
        status.set(Some(format!("已加载 {count} 个本机字体")));
        // Fonts are ready: start rendering pages and thumbnails.
        log::debug!("local fonts: leaving loading state");
        reader.finish_loading();
    });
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
                log::debug!("local fonts: fallback candidate {candidate}");
                return Some(bytes.clone());
            }
        }
    }

    None
}

/// Bytes of the last opened document: DOCX lays out at open time and reopens for late fonts.
static LAST_DOC: Mutex<Option<(String, Vec<u8>)>> = Mutex::new(None);
/// Built-in fonts needed by the current document (known after open, before render).
static NEEDED_FONTS: Mutex<Vec<crate::remote_fonts::Preset>> = Mutex::new(Vec::new());

/// Detect DOCX by checking for `word/document.xml` inside the zip.
fn is_docx(bytes: &[u8]) -> bool {
    bytes
        .windows(b"word/document.xml".len())
        .any(|window| window == b"word/document.xml")
}

/// Download built-in CJK fonts on demand and inject them.
///
/// The needed presets are known after open and before render (see [`NEEDED_FONTS`]);
/// they are the fallback when local fonts are unavailable (HTTP, no permission, no match).
fn apply_remote_font(mut reader: ReaderHandle, mut status: Signal<Option<String>>) {
    spawn(async move {
        let needed = NEEDED_FONTS.lock().expect("needed fonts").clone();
        status.set(Some(format!(
            "正在下载内置字体（{}）…",
            crate::remote_fonts::describe(&needed)
        )));
        let Some((fonts, fallback)) = crate::remote_fonts::load_presets(&needed).await else {
            status.set(Some("内置字体下载失败，部分文字可能缺失".to_owned()));
            reader.finish_loading();
            return;
        };
        // Display core (tiles): DOCX reopens with fonts.
        ofdbox_reader_ui::web_tiles::set_fonts(fonts.clone(), fallback.clone());
        reader.set_tile_generation(ofdbox_reader_ui::web_tiles::generation());
        reader.bump_tile_blobs();
        // Text session: DOCX must reopen; other documents only invalidate their caches.
        let last = LAST_DOC.lock().expect("last doc").clone();
        match last {
            Some((name, doc_bytes)) if is_docx(&doc_bytes) => {
                log::debug!("remote font: reopening DOCX to use built-in fonts");
                reader.reopen_with_fonts(name, doc_bytes, fonts, fallback);
                reader.set_tile_generation(ofdbox_reader_ui::web_tiles::generation());
                reader.bump_tile_blobs();
            }
            _ => reader.load_local_fonts_with_fallback_shared(fonts, fallback),
        }
        status.set(Some("已加载内置字体".to_owned()));
        // Fonts are ready: start rendering pages and thumbnails.
        reader.finish_loading();
    });
}

fn open_loaded_document(
    mut reader: ReaderHandle,
    font_status: Signal<Option<String>>,
    font_prompt: Signal<bool>,
    name: String,
    bytes: Vec<u8>,
) {
    let mut prompt = font_prompt;
    prompt.set(false);
    let mut status = font_status;
    status.set(None);

    // DOCX has no embedded fonts and lays out at open time; the web build must load fonts first.
    let docx = is_docx(&bytes);
    *LAST_DOC.lock().expect("last doc") = Some((name.clone(), bytes.clone()));

    // Enter loading state: render only after document and fonts are ready.
    reader.set_loading_message(Some("正在加载文档…".to_owned()));

    // Watchdog: force the loading state to end after 20 s in case font loading hangs.
    spawn(async move {
        let _ = document::eval("await new Promise((resolve) => setTimeout(resolve, 20000));").await;
        let mut guard = reader;
        if (guard.loading_message)().is_some() {
            log::warn!("loading timeout: forcing the loading state to end");
            guard.finish_loading();
        }
    });

    // Install the document into the display core: the web has no custom protocol, tiles are blobs.
    match ofdbox_reader_ui::web_tiles::install(bytes.clone()) {
        Ok(generation) => {
            reader.set_web_tiles(true);
            reader.set_tile_generation(generation);
            ofdbox_reader_ui::web_tiles::set_compact_level((reader.compact_level)());
            reader.bump_tile_blobs();
        }
        Err(error) => {
            log::debug!("web tiles: install failed, falling back to whole-page rendering: {error}");
            reader.set_web_tiles(false);
        }
    }

    reader.open_bytes(name, bytes);

    // Document is open: declared names are known before rendering, which decides the presets.
    let names = reader.font_names();
    let needed = crate::remote_fonts::needed_presets(&names);
    log::debug!("web fonts: document declares {names:?}, built-in needed {needed:?}");
    *NEEDED_FONTS.lock().expect("needed fonts") = needed;

    // In tile mode the text session does not render whole pages, so `has_missing_fonts` stays
    // stale; missing fonts must come from display-core diagnostics (wasm has no system fonts).
    let needs_local_fonts =
        docx || reader.has_missing_fonts() || ofdbox_reader_ui::web_tiles::needs_fonts(0);
    if needs_local_fonts {
        load_local_fonts(reader, font_status, font_prompt);
    } else {
        reader.finish_loading();
    }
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

/// Web layout: same as desktop, sidebar on the left and toolbar/page on the right.
#[component]
pub fn App() -> Element {
    let mut reader = use_reader();
    let mut panel = use_signal(|| Some(SidePanelKind::Thumbnails));

    use_effect(move || {
        let level = (reader.compact_level)();
        if ofdbox_reader_ui::web_tiles::set_compact_level(level) {
            let mut reader = reader;
            reader.bump_tile_blobs();
        }
    });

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
    let mut font_prompt = use_signal(|| false);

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
                        OpenFileButton {
                            label: "打开文档",
                            on_load: move |(name, bytes)| {
                                open_loaded_document(reader, font_status, font_prompt, name, bytes);
                                panel.set(Some(SidePanelKind::Thumbnails));
                            },
                        }
                        if let Some(name) = file_name.clone() {
                            div { class: "file-name", title: "{name}", "{name}" }
                        }
                    } else {
                        OpenFileButton {
                            label: "+",
                            on_load: move |(name, bytes)| {
                                open_loaded_document(reader, font_status, font_prompt, name, bytes);
                                panel.set(Some(SidePanelKind::Thumbnails));
                            },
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
                                    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
                                    let js = format!(
                                        "const a = document.createElement('a'); a.href = 'data:application/octet-stream;base64,{encoded}'; a.download = {}; document.body.appendChild(a); a.click(); a.remove();",
                                        js_string(&name)
                                    );
                                    spawn(async move {
                                        let _ = document::eval(&js).await;
                                    });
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
                FloatingPanel { reader }
                SettingsDialog { reader }
                if password_required {
                    PasswordDialog {
                        message: password_error,
                        on_submit: move |password| reader.submit_password(password),
                        on_cancel: move |_| reader.cancel_password(),
                    }
                }
                FontDialog {
                    prompt: font_prompt(),
                    status: font_status(),
                    on_load: move |_| load_local_fonts(reader, font_status, font_prompt),
                    on_close: move |_| {
                        let mut status = font_status;
                        status.set(None);
                        font_prompt.set(false);
                    },
                }
            }
        }
    }
}
