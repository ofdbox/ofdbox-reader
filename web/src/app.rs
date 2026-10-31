use base64::Engine as _;
use dioxus::prelude::*;
use ofdbox_reader_ui::{
    FloatingPanel, FontDialog, FontMatchPolicy, OpenFileButton, PageStage, PasswordDialog,
    ReaderHandle, ReaderStyles, ReaderToolbar, SidePanelBody, SidePanelButton, SidePanelKind,
    ThumbnailOptions, use_reader,
};
use std::sync::Mutex;

/// 把字符串转成可嵌入 JS 的单引号字面量。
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
/// 点击图标：同一种面板再次点击时收起。
fn toggle_panel(mut panel: Signal<Option<SidePanelKind>>, kind: SidePanelKind) {
    if panel() == Some(kind) {
        panel.set(None);
    } else {
        panel.set(Some(kind));
    }
}
/// 通过 Local Font Access API 读取本机字体，匹配文档声明的字体名后注入渲染器。
///
/// 拿不到本机字体（HTTP 环境/未授权/没匹配到）时，按需下载内置字体兜底。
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
    let mut names = reader.font_names();
    let document_names = names.clone();
    log::debug!("local fonts: document declares {names:?}");

    names.extend(policy.final_fallback.iter().cloned());
    names.sort();
    names.dedup();

    spawn(async move {
        if CACHED_FALLBACK.lock().expect("fallback cache").is_none()
            && let Some(bytes) = read_cached_fallback().await
        {
            // 兜底字体可能是十几 MB 的完整字库，读取/注入都很慢，过大的忽略。
            if bytes.len() <= 4 * 1024 * 1024 {
                *CACHED_FALLBACK.lock().expect("fallback cache") = Some(bytes.clone());
                reader.load_local_fonts_with_fallback(Vec::new(), Some(bytes));
                status.set(Some("使用缓存字体，正在读取本机字体…".to_owned()));
            } else {
                log::debug!("local fonts: 缓存兜底字体 {} 字节过大，忽略", bytes.len());
            }
        }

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
                if (matched.length >= 32) break;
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
            log::debug!("local fonts: queryLocalFonts is not supported（HTTP 环境），改用内置字体");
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
            // 拿不到本机字体时用内置宋体兜底，至少保证文字能显示。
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
            let data_url = parts.next().unwrap_or_default();

            let Some((_, encoded)) = data_url.split_once(',') else {
                log::debug!("local fonts: invalid data URL for {family}");
                continue;
            };
            let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
                log::debug!("local fonts: failed to decode font data for {family}");
                continue;
            };

            fonts.push((format!("{family}\n{full_name}\n{postscript}"), bytes));
        }

        if fonts.is_empty() {
            log::debug!("local fonts: no matching local font found，改用内置字体");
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
        let cache_bytes = fallback.clone();
        // 字体字节转成 Arc：文本会话和 web tile 显示核心共用同一份。
        let shared: Vec<(String, std::sync::Arc<[u8]>)> = fonts
            .into_iter()
            .map(|(names, bytes)| (names, std::sync::Arc::from(bytes)))
            .collect();
        let fallback: Option<std::sync::Arc<[u8]>> = fallback.map(std::sync::Arc::from);
        reader.load_local_fonts_with_fallback_shared(shared.clone(), fallback.clone());
        ofdbox_reader_ui::web_tiles::set_fonts(shared.clone(), fallback.clone());
        reader.set_tile_generation(ofdbox_reader_ui::web_tiles::generation());
        reader.bump_tile_blobs();
        // DOCX 排版在打开时完成：字体晚到要重开一次，保留当前阅读位置。
        if let Some((name, bytes)) = LAST_DOC.lock().expect("last doc").clone()
            && is_docx(&bytes)
        {
            log::debug!("local fonts: 重开 DOCX 以使用本机字体");
            reader.reopen_with_fonts(name, bytes, shared, fallback);
            reader.set_tile_generation(ofdbox_reader_ui::web_tiles::generation());
            reader.bump_tile_blobs();
            log::debug!("local fonts: DOCX 重开完成");
        }
        prompt.set(false);
        status.set(Some(format!("已加载 {count} 个本机字体")));
        // 字体就绪，先恢复渲染；缓存写入等慢操作放后台，不能挡住界面。
        log::debug!("local fonts: 结束加载态");
        reader.finish_loading();
        if let Some(bytes) = cache_bytes {
            *CACHED_FALLBACK.lock().expect("fallback cache") = Some(bytes.clone());
            // 兜底字体可能有十几 MB，转 base64 写 IndexedDB 很慢；小字体才缓存。
            if bytes.len() <= 4 * 1024 * 1024 {
                spawn(async move { write_cached_fallback(&bytes).await });
            } else {
                log::debug!("local fonts: 兜底字体 {} 字节过大，跳过缓存", bytes.len());
            }
        }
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

static CACHED_FALLBACK: Mutex<Option<Vec<u8>>> = Mutex::new(None);

/// 最近一次打开的文档字节：DOCX 排版在打开时完成，字体晚到要重开一次。
static LAST_DOC: Mutex<Option<(String, Vec<u8>)>> = Mutex::new(None);

/// 当前文档需要哪些内置字体（打开后、渲染前确定）。
static NEEDED_FONTS: Mutex<Vec<crate::remote_fonts::Preset>> = Mutex::new(Vec::new());

/// 判断是不是 DOCX（zip 里有 `word/document.xml`）。
fn is_docx(bytes: &[u8]) -> bool {
    bytes
        .windows(b"word/document.xml".len())
        .any(|window| window == b"word/document.xml")
}

fn apply_cached_fallback(reader: &mut ReaderHandle) {
    if let Some(bytes) = CACHED_FALLBACK.lock().expect("fallback cache").as_ref() {
        let fallback = std::sync::Arc::<[u8]>::from(bytes.clone());
        reader.load_local_fonts_with_fallback_shared(Vec::new(), Some(fallback.clone()));
        // 显示核心（web tile）也要用同一份兜底字体。
        ofdbox_reader_ui::web_tiles::set_fonts(Vec::new(), Some(fallback));
        reader.set_tile_generation(ofdbox_reader_ui::web_tiles::generation());
        reader.bump_tile_blobs();
    }
}

/// 按需下载内置中文字体并注入。
///
/// 需要哪几种字体在文档打开后、渲染前就确定了（见 [`NEEDED_FONTS`]）；
/// 拿不到本机字体（HTTP 环境/未授权/没匹配到）时用它兜底。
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
        // 显示核心（tile）：DOCX 会用字体重开。
        ofdbox_reader_ui::web_tiles::set_fonts(fonts.clone(), fallback.clone());
        reader.set_tile_generation(ofdbox_reader_ui::web_tiles::generation());
        reader.bump_tile_blobs();
        // 文本会话：DOCX 排版在打开时完成，必须重开；其它文档注入后失效缓存即可。
        let last = LAST_DOC.lock().expect("last doc").clone();
        match last {
            Some((name, doc_bytes)) if is_docx(&doc_bytes) => {
                log::debug!("remote font: 重开 DOCX 以使用内置字体");
                reader.reopen_with_fonts(name, doc_bytes, fonts, fallback);
                reader.set_tile_generation(ofdbox_reader_ui::web_tiles::generation());
                reader.bump_tile_blobs();
            }
            _ => reader.load_local_fonts_with_fallback_shared(fonts, fallback),
        }
        status.set(Some("已加载内置字体".to_owned()));
        // 字体就绪，开始渲染页面与缩略图。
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

    // DOCX 没有内嵌字体，打开时就要排版；Web 端必须先拿到字体。
    let docx = is_docx(&bytes);
    *LAST_DOC.lock().expect("last doc") = Some((name.clone(), bytes.clone()));

    // 进入加载态：文档和字体都就绪后才渲染，避免先显示缺字的半成品。
    reader.set_loading_message(Some("正在加载文档…".to_owned()));

    // 兜底：万一字体流程卡住，20 秒后强制结束加载态，避免界面一直停在 loading。
    spawn(async move {
        let _ = document::eval("await new Promise((resolve) => setTimeout(resolve, 20000));")
            .await;
        let mut guard = reader;
        if (guard.loading_message)().is_some() {
            log::warn!("loading timeout：强制结束加载态");
            guard.finish_loading();
        }
    });

    // 先给显示核心装一份文档：Web 端没有自定义协议，tile 由 wasm 侧光栅化成 blob。
    match ofdbox_reader_ui::web_tiles::install(bytes.clone()) {
        Ok(generation) => {
            reader.set_web_tiles(true);
            reader.set_tile_generation(generation);
            reader.bump_tile_blobs();
        }
        Err(error) => {
            log::debug!("web tiles: 装载失败，退回整页渲染: {error}");
            reader.set_web_tiles(false);
        }
    }

    reader.open_bytes(name, bytes);

    // 文档已打开：声明的字体名在渲染前就能拿到，据此决定要下载哪几种内置字体。
    let names = reader.font_names();
    let needed = crate::remote_fonts::needed_presets(&names);
    log::debug!("web fonts: 文档声明 {names:?}，需要内置 {needed:?}");
    *NEEDED_FONTS.lock().expect("needed fonts") = needed;

    // tile 模式下文本会话不整页渲染，`has_missing_fonts` 不会更新，缺字体要看
    // 显示核心构建出来的页面诊断（wasm 上没有系统字体兜底）；DOCX 则一定要字体。
    let needs_local_fonts =
        docx || reader.has_missing_fonts() || ofdbox_reader_ui::web_tiles::needs_fonts(0);
    apply_cached_fallback(&mut reader);
    if needs_local_fonts {
        load_local_fonts(reader, font_status, font_prompt);
    } else {
        reader.finish_loading();
    }
}

async fn read_cached_fallback() -> Option<Vec<u8>> {
    let mut eval = document::eval(
        r#"
        try {
            const request = indexedDB.open('ofdbox-reader', 1);
            request.onupgradeneeded = () => request.result.createObjectStore('fonts');
            const db = await new Promise((resolve, reject) => {
                request.onsuccess = () => resolve(request.result);
                request.onerror = () => reject(request.error);
            });
            const value = await new Promise((resolve, reject) => {
                const tx = db.transaction('fonts', 'readonly').objectStore('fonts').get('fallback');
                tx.onsuccess = () => resolve(tx.result);
                tx.onerror = () => reject(tx.error);
            });
            dioxus.send(value ? value.name + '\n' + value.data : '');
        } catch (_) {
            dioxus.send('');
        }
        "#,
    );
    let payload = eval.recv::<String>().await.ok()?;
    let (_, data) = payload.split_once('\n')?;
    base64::engine::general_purpose::STANDARD.decode(data).ok()
}

async fn write_cached_fallback(bytes: &[u8]) {
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut eval = document::eval(
        r#"
        try {
            const data = await dioxus.recv();
            const request = indexedDB.open('ofdbox-reader', 1);
            request.onupgradeneeded = () => request.result.createObjectStore('fonts');
            const db = await new Promise((resolve, reject) => {
                request.onsuccess = () => resolve(request.result);
                request.onerror = () => reject(request.error);
            });
            await new Promise((resolve, reject) => {
                const tx = db.transaction('fonts', 'readwrite').objectStore('fonts');
                tx.put({ name: 'cached-cjk', data }, 'fallback');
                tx.oncomplete = () => resolve();
                tx.onerror = () => reject(tx.error);
            });
            dioxus.send(true);
        } catch (_) {
            dioxus.send(false);
        }
        "#,
    );
    if eval.send(data).is_ok() {
        let _ = eval.recv::<bool>().await;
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

/// Web 版布局：与桌面版一致，左侧栏 + 右侧工具栏/页面。
#[component]
pub fn App() -> Element {
    let mut reader = use_reader();
    let mut panel = use_signal(|| Some(SidePanelKind::Thumbnails));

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
