//! OFDBox Reader shell: Tauri 2 commands and the `ofdbox://` pixel transport.
//!
//! The UI never receives document bytes from the shell. It asks for metadata through
//! commands and for pixels through the custom protocol:
//!
//! - `GET {base}/tile/{page}/{dpi}/{col}/{row}.png?g={generation}` 鈫?PNG tile
//! - `GET {base}/thumb/{page}.png?w={width}` 鈫?PNG thumbnail
//!
//! `base` is platform specific; the UI asks [`protocol_base`] once at startup. All engine work
//! happens on the document thread behind [`EngineHandle`].

mod android_name;

use std::borrow::Cow;

use ofdbox_reader_engine::{
    AttachmentInfo, DocInfo, EngineError, EngineHandle, EngineStats, SearchBatch, SearchHit,
    SelectionInfo, TextPos,
};
use ofdbox_reader_view::parse_tile_uri;
use tauri::http::{Response, StatusCode, header};
use tauri::{Manager, State};
use tauri_plugin_fs::{FilePath, FsExt, OpenOptions as FsOpenOptions};

/// Fonts bundled with the app (Noto GB2312 subsets, SIL OFL 1.1; see ui/public/fonts/OFL.txt).
/// The aliases mirror `ui/src/lib/fonts.ts`: Android has no system font directory for
/// `SystemFonts` to search, so an unmatched Latin family (Calibri/Cambria) would otherwise
/// fall back to the CJK face and break DOCX/PPTX pagination.
const FONTS: &[(&str, &[u8])] = &[
    (
        "ofdbox-hei\n黑体\nSimHei\nHeiti\nMicrosoft YaHei\n微软雅黑",
        include_bytes!("../../ui/public/fonts/ofdbox-hei-gb2312.ttf"),
    ),
    (
        "ofdbox-kai\n楷体\nKaiTi\nSTKaiti\nKaiTi_GB2312",
        include_bytes!("../../ui/public/fonts/ofdbox-kai-gb2312.ttf"),
    ),
    (
        "ofdbox-song\n宋体\nSimSun\nSTSong\nSongti SC\nFangSong\n仿宋",
        include_bytes!("../../ui/public/fonts/ofdbox-song-gb2312.ttf"),
    ),
    (
        // Calibri and Cambria set the line height of most Word documents; substituting the
        // CJK face makes lines about 15% taller and changes pagination and float placement.
        "ofdbox-latin\nCarlito\nCalibri\nCaladea\nCambria",
        include_bytes!("../../ui/public/fonts/ofdbox-latin.ttf"),
    ),
    (
        // Courier New is what forms and invoices use for Latin runs, and its 0.6 em advance is
        // what the documents' DeltaX is built on; the CJK faces are proportional and overflow.
        "ofdbox-mono\nCourier New\nCourier\nConsolas\nMenlo\nMonaco\nmonospace",
        include_bytes!("../../ui/public/fonts/ofdbox-mono.ttf"),
    ),
];

/// Shared engine handle: one document per window.
struct AppState {
    engine: EngineHandle,
}

/// Removes a legacy browser service worker before any page script runs.
///
/// Tauri serves the bundled frontend itself, so the offline worker used by the web build is
/// unnecessary. Older Tauri builds registered one; WebView2 can keep serving its cached app
/// shell after the desktop app updates, leaving the boot overlay on screen. This runs from the
/// Tauri initialization script even when the old worker serves cached HTML, clears the
/// registration and caches, and reloads once to leave the old worker's control.
const LEGACY_SERVICE_WORKER_CLEANUP: &str = r#"
(function () {
  try {
    if (window.top !== window || !('serviceWorker' in navigator)) return;
    // A cached old Tauri page may still try to register its worker when it loads. Stop that
    // before the cleanup below hands control back to a fresh page.
    try {
      navigator.serviceWorker.register = function () {
        return Promise.reject(new Error('service workers are disabled in the Tauri shell'));
      };
    } catch (error) {}
    var flag = 'ofdbox:service-worker-reset';
    var alreadyReset = false;
    try { alreadyReset = Boolean(sessionStorage.getItem(flag)); } catch (error) {}
    var controlled = Boolean(navigator.serviceWorker.controller);
    navigator.serviceWorker
      .getRegistrations()
      .then(function (registrations) {
        return Promise.all(
          registrations.map(function (registration) {
            return registration.unregister();
          })
        );
      })
      .then(function () {
        if (!window.caches) return undefined;
        return caches.keys().then(function (keys) {
          return Promise.all(
            keys.map(function (key) {
              return caches.delete(key);
            })
          );
        });
      })
      .then(function () {
        if (!controlled || alreadyReset) return;
        try { sessionStorage.setItem(flag, '1'); } catch (error) { return; }
        location.reload();
      })
      .catch(function () {});
  } catch (error) {}
})();
"#;

/// Read a document from a filesystem path or from an Android `content://` URI.
///
/// Tauri's IPC cannot carry raw bodies on Android, so the bytes are read inside the shell:
/// `tauri-plugin-fs` resolves a content URI to a file descriptor through the platform API.
fn read_document(app: &tauri::AppHandle, path: &str) -> std::io::Result<Vec<u8>> {
    if path.starts_with("content://") || path.starts_with("file://") {
        let file_path: FilePath = path.parse().map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid document URI")
        })?;
        let mut options = FsOpenOptions::new();
        options.read(true);
        let mut file = app.fs().open(file_path, options.clone())?;
        let mut bytes = Vec::new();
        use std::io::Read;
        file.read_to_end(&mut bytes)?;
        return Ok(bytes);
    }
    std::fs::read(path)
}

/// Write attachment bytes to a plain path or to a file URI returned by the save dialog.
fn write_attachment_file(
    app: &tauri::AppHandle,
    path: &str,
    bytes: &[u8],
) -> Result<(), EngineError> {
    if path.starts_with("content://") || path.starts_with("file://") {
        let file_path: FilePath = path
            .parse()
            .map_err(|_| EngineError::new("io", "invalid attachment destination URI"))?;
        let mut options = FsOpenOptions::new();
        options.write(true).create(true).truncate(true);
        let mut file = app
            .fs()
            .open(file_path, options)
            .map_err(|error| EngineError::new("io", error.to_string()))?;
        use std::io::Write;
        file.write_all(bytes)
            .map_err(|error| EngineError::new("io", error.to_string()))?;
        file.flush()
            .map_err(|error| EngineError::new("io", error.to_string()))?;
        return Ok(());
    }
    std::fs::write(path, bytes).map_err(|error| EngineError::new("io", error.to_string()))
}

/// File name to show for a path or URI.
///
/// Android's picker returns `content://` URIs; some providers name the file inside the
/// document id (`primary:Download/report.pdf`) and some only give an opaque id
/// (`msf:1000000123`), which carries no name at all.
fn document_name(path: &str) -> String {
    let decoded = percent_decode(path);
    let candidate = if decoded.starts_with("content://") || decoded.starts_with("file://") {
        saf_document_name(&decoded)
    } else {
        decoded
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .map(str::to_owned)
    };
    // A document reopened from the cache is a copy named `hash-original`.
    let candidate = candidate.map(strip_cached_prefix);
    match candidate {
        Some(name) if name.contains('.') && !name.starts_with('.') => name,
        _ => "document".to_owned(),
    }
}

/// Drops the hash a cached copy is prefixed with (opened_copy_path writes hash-name).
fn strip_cached_prefix(name: String) -> String {
    match name.split_once('-') {
        Some((prefix, rest))
            if !rest.is_empty()
                && prefix.len() == 16
                && prefix
                    .chars()
                    .all(|character| character.is_ascii_hexdigit()) =>
        {
            rest.to_owned()
        }
        _ => name,
    }
}
/// Last path segment of a SAF document id, e.g. `primary:Download/report.pdf` -> `report.pdf`.
fn saf_document_name(uri: &str) -> Option<String> {
    let rest = match uri.find("/document/") {
        Some(index) => &uri[index + "/document/".len()..],
        None => uri,
    };
    let id = rest.split('?').next().unwrap_or(rest);
    let after_colon = match id.find(':') {
        Some(index) => &id[index + 1..],
        None => id,
    };
    after_colon
        .split('/')
        .rfind(|segment| !segment.is_empty())
        .map(str::to_owned)
}

/// Decodes `%XX` escapes; URIs quote the path separators and non-ASCII names.
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// What `open_document` answers: the engine's document info plus the path the UI should
/// remember for the recent list.
#[derive(serde::Serialize)]
struct OpenedDocument {
    #[serde(flatten)]
    info: DocInfo,
    /// Reopen path. Content URIs are copied into app storage once, because the grant the
    /// picker hands out does not survive a process restart.
    path: String,
}

/// Where the copy for a source lives, when the shell can keep one.
fn opened_copy_path(
    app: &tauri::AppHandle,
    source: &str,
    name: &str,
) -> Option<std::path::PathBuf> {
    // The copy lives in the cache directory: it is a convenience for the recent list, and
    // the system may reclaim it (a missing copy only costs one re-pick).
    let directory = app.path().app_cache_dir().ok()?.join("opened");
    std::fs::create_dir_all(&directory).ok()?;
    // The provider name can contain separators or characters the file system rejects.
    let safe: String = name
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in source.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    Some(directory.join(format!("{hash:016x}-{safe}")))
}

/// Path the UI can reopen later: the original path, or a cached copy for content URIs.
fn stable_path(app: &tauri::AppHandle, source: &str, name: &str, bytes: &[u8]) -> String {
    if !source.starts_with("content://") {
        return source.to_owned();
    }
    let Some(path) = opened_copy_path(app, source, name) else {
        return source.to_owned();
    };
    // Reuse the copy when it is already there and still the same size.
    let reuse = std::fs::metadata(&path).is_ok_and(|meta| meta.len() == bytes.len() as u64);
    if !reuse {
        let _ = std::fs::write(&path, bytes);
    }
    if let Some(directory) = path.parent() {
        prune_opened_cache(directory);
    }
    path.to_string_lossy().into_owned()
}

/// Path of the cached copy for this source, when one was already written.
fn cached_copy(app: &tauri::AppHandle, source: &str, name: &str) -> Option<std::path::PathBuf> {
    if !source.starts_with("content://") {
        return None;
    }
    let path = opened_copy_path(app, source, name)?;
    path.exists().then_some(path)
}

/// Keeps the reopened copies bounded: newest kept, oldest dropped once the directory
/// passes the file count or the byte budget.
fn prune_opened_cache(directory: &std::path::Path) {
    const MAX_FILES: usize = 25;
    const MAX_BYTES: u64 = 1024 * 1024 * 1024;

    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, u64, std::path::PathBuf)> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            Some((meta.modified().ok()?, meta.len(), entry.path()))
        })
        .collect();
    files.sort_by_key(|entry| std::cmp::Reverse(entry.0));

    let mut total = 0_u64;
    for (index, (_, size, path)) in files.iter().enumerate() {
        total = total.saturating_add(*size);
        if index >= MAX_FILES || total > MAX_BYTES {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Drops the cached copies behind the recent list.
#[tauri::command]
fn clear_opened_cache(app: tauri::AppHandle) -> Result<(), String> {
    let directory = app
        .path()
        .app_cache_dir()
        .map_err(|error| error.to_string())?
        .join("opened");
    if directory.exists() {
        std::fs::remove_dir_all(&directory).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn open_document(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    path: String,
    password: Option<String>,
) -> Result<OpenedDocument, EngineError> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let started = std::time::Instant::now();
        // The title is what the user sees in the reader and in the recent list, so ask the
        // content provider first; the URI/path parsing is the fallback when the provider
        // only hands out an opaque id.
        let name = app
            .get_webview_window("main")
            .and_then(|window| android_name::display_name(&window, &path))
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| document_name(&path));
        let named = started.elapsed();

        // A document opened before is already cached, so skip the slow provider read.
        let cached = cached_copy(&app, &path, &name);
        if let Some(cached) = cached
            && let Ok(bytes) = std::fs::read(&cached)
        {
            let size = bytes.len();
            let info = engine.open_bytes(&name, bytes, password)?;
            eprintln!(
                "open hit  uri={} name={:.0}ms total={:.0}ms bytes={} ({:.1} MiB)",
                path.starts_with("content://"),
                named.as_secs_f64() * 1000.0,
                started.elapsed().as_secs_f64() * 1000.0,
                size,
                size as f64 / (1024.0 * 1024.0)
            );
            return Ok(OpenedDocument {
                info,
                path: cached.to_string_lossy().into_owned(),
            });
        }

        let bytes = read_document(&app, &path)
            .map_err(|error| EngineError::new("io", error.to_string()))?;
        let read = started.elapsed();
        let stored = stable_path(&app, &path, &name, &bytes);
        let copied = started.elapsed();
        let size = bytes.len();
        let info = engine.open_bytes(&name, bytes, password)?;
        eprintln!(
            "open cold uri={} name={:.0}ms read={:.0}ms copy={:.0}ms total={:.0}ms bytes={} ({:.1} MiB)",
            path.starts_with("content://"),
            named.as_secs_f64() * 1000.0,
            (read - named).as_secs_f64() * 1000.0,
            (copied - read).as_secs_f64() * 1000.0,
            started.elapsed().as_secs_f64() * 1000.0,
            size,
            size as f64 / (1024.0 * 1024.0)
        );
        Ok(OpenedDocument {
            info,
            path: stored,
        })
    })
    .await
    .map_err(|error| EngineError::new("engine", error.to_string()))?
}

/// Document the system asked the app to open ("Open with"), consumed once.
///
/// The Android activity writes the URI into the app's own storage, so this keeps working when
/// the WebView was recreated in between.
/// Appends to the diagnostic file the Android side also writes, because logcat output from a
/// release build is not reliably visible.
fn diag(message: &str) {
    use std::io::Write;
    use std::sync::OnceLock;
    use std::time::Instant;
    /// Milliseconds since the shell started: enough to order the render events.
    static START: OnceLock<Instant> = OnceLock::new();
    let elapsed = START.get_or_init(Instant::now).elapsed().as_millis();
    let path = "/sdcard/Android/data/com.ofdbox.reader/files/diag.log";
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "[{elapsed:>8} ms] {message}");
    }
}

#[tauri::command]
fn take_pending_open(app: tauri::AppHandle) -> Option<String> {
    const PENDING: &str = "pending-open.txt";
    // `app_data_dir` is `<files>/<bundle id>` on Android while the activity writes into
    // `<files>`, so both places are checked.
    let mut candidates = Vec::new();
    if let Ok(directory) = app.path().app_data_dir() {
        candidates.push(directory.join(PENDING));
        // The activity writes into `filesDir`, which is `<data>/files` on Android.
        candidates.push(directory.join("files").join(PENDING));
        if let Some(parent) = directory.parent() {
            candidates.push(parent.join(PENDING));
            candidates.push(parent.join("files").join(PENDING));
        }
    }
    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        diag(&format!("rust: polling {candidates:?}"));
    }
    for file in &candidates {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        let _ = std::fs::remove_file(file);
        let uri = text.trim().to_owned();
        eprintln!("open: external request {uri}");
        diag(&format!("rust: handing over {uri}"));
        return (!uri.is_empty()).then_some(uri);
    }
    None
}

#[tauri::command]
fn close_document(state: State<'_, AppState>) {
    state.engine.close();
}

#[tauri::command]
async fn search(state: State<'_, AppState>, query: String) -> Result<Vec<SearchHit>, EngineError> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.search(&query))
        .await
        .map_err(|error| EngineError::new("engine", error.to_string()))?
}

/// Stream search results: one event per matching page, so a 1600-page document lists its first
/// hits in about a second instead of blocking until the whole scan finishes.
#[tauri::command]
async fn search_stream(
    state: State<'_, AppState>,
    query: String,
    channel: tauri::ipc::Channel<SearchBatch>,
) -> Result<(), EngineError> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.search_stream(&query, Box::new(move |batch| channel.send(batch).is_ok()))
    })
    .await
    .map_err(|error| EngineError::new("engine", error.to_string()))?
}

#[tauri::command]
fn cancel_search(state: State<'_, AppState>) {
    state.engine.cancel_search();
}

#[tauri::command]
fn engine_stats(state: State<'_, AppState>) -> EngineStats {
    state.engine.stats()
}

#[tauri::command]
fn engine_generation(state: State<'_, AppState>) -> u64 {
    state.engine.generation()
}

/// Names of the fonts that built pages reported as missing.
#[tauri::command]
fn missing_fonts(state: State<'_, AppState>) -> Vec<String> {
    state.engine.missing_fonts()
}

/// Embedded attachments of the open document.
#[tauri::command]
fn attachments(state: State<'_, AppState>) -> Vec<AttachmentInfo> {
    state.engine.attachments()
}

/// Read one attachment and write it to the path chosen in the save dialog.
#[tauri::command]
async fn save_attachment(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: u64,
    path: String,
) -> Result<(), EngineError> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = engine.attachment_bytes(id)?;
        write_attachment_file(&app, &path, &bytes)
    })
    .await
    .map_err(|error| EngineError::new("engine", error.to_string()))?
}

/// Text position under a page point (millimetres); `null` when there is no text there.
#[tauri::command]
fn hit_test(
    state: State<'_, AppState>,
    page: usize,
    x: f64,
    y: f64,
) -> Result<Option<TextPos>, EngineError> {
    state.engine.hit_test(page, x, y)
}

/// Selected text and the rectangles to highlight between two text positions.
#[tauri::command]
fn selection(
    state: State<'_, AppState>,
    anchor: TextPos,
    focus: TextPos,
) -> Result<SelectionInfo, EngineError> {
    state.engine.selection(anchor, focus)
}

/// Apply the render settings dialog: compaction changes the scene immediately (the returned
/// generation tells the UI to reload its tiles); the backend applies to the next document.
#[tauri::command]
fn set_render_options(
    state: State<'_, AppState>,
    compact: String,
    backend: String,
) -> Result<f64, EngineError> {
    use ofdbox_reader_view::CompactLevel;
    let level = match compact.as_str() {
        "off" => CompactLevel::Off,
        "balanced" => CompactLevel::Balanced,
        "aggressive" => CompactLevel::Aggressive,
        _ => CompactLevel::Safe,
    };
    let applied = state.engine.set_backend(&backend)?;
    eprintln!("[ofdbox] render backend for the next document: {applied}");
    let generation = state.engine.set_compact_level(level);
    Ok(generation as f64)
}

#[tauri::command]
fn render_options(state: State<'_, AppState>) -> ofdbox_reader_engine::RenderOptionsInfo {
    state.engine.render_options()
}

/// Frontend diagnostics: lets the WebView report UI state to the shell's stderr, which is the
/// only channel available when a headless probe cannot attach to the WebView.
///
/// The same lines also go to the diagnostic file, because logcat output of a release build is
/// not reliably readable after the buffer rotates.
#[tauri::command]
fn frontend_log(message: String) {
    eprintln!("[ui] {message}");
    diag(&format!("ui: {message}"));
}

/// Base URL the WebView must use for the custom protocol.
///
/// Windows and Android intercept custom schemes as `http://<scheme>.localhost`; macOS and Linux
/// serve them natively as `<scheme>://localhost`.
#[tauri::command]
fn protocol_base() -> &'static str {
    if cfg!(windows) || cfg!(target_os = "android") {
        "http://ofdbox.localhost"
    } else {
        "ofdbox://localhost"
    }
}

fn png_response(bytes: Vec<u8>) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .header(header::CONTENT_TYPE, "image/png")
        // The URL carries the engine generation, so a tile never changes behind the same URL:
        // let the WebView keep it. `<img>` tiles then come straight out of the image cache,
        // which is what makes zooming back to a previous level instant.
        // The WebView's HTTP cache cannot be cleared or bounded by the app (the tiles are
        // served from a custom scheme and caches.delete does not reach it), so nothing is
        // written there; the engine keeps the encoded PNGs in its own budgeted cache.
        .header(header::CACHE_CONTROL, "no-store, no-cache, must-revalidate")
        // The WebView origin (`http://tauri.localhost`) differs from the protocol origin, so
        // the fetch is cross-origin: without this header the browser drops every tile.
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(Cow::Owned(bytes))
        .unwrap_or_else(|_| status_response(StatusCode::INTERNAL_SERVER_ERROR))
}

/// Raw RGBA8 tile: the WebView paints it directly, skipping PNG encode and decode (~2x faster).
fn rgba_response(width: u32, height: u32, bytes: Vec<u8>) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "x-tile-width, x-tile-height",
        )
        .header("x-tile-width", width)
        .header("x-tile-height", height)
        .body(Cow::Owned(bytes))
        .unwrap_or_else(|_| status_response(StatusCode::INTERNAL_SERVER_ERROR))
}

fn status_response(status: StatusCode) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(Cow::Borrowed(&[][..]))
        .expect("static response")
}

/// Route one protocol request to the engine.
fn respond(engine: &EngineHandle, uri: &str) -> Response<Cow<'static, [u8]>> {
    let response = route(engine, uri);
    if std::env::var_os("OFDBOX_PROTOCOL_LOG").is_some()
        && (response.status() != StatusCode::OK || uri.contains("/thumb/"))
    {
        eprintln!("[protocol] {} -> {}", truncate(uri), response.status());
    }
    response
}

fn truncate(uri: &str) -> &str {
    const MAX: usize = 120;
    if uri.len() <= MAX { uri } else { &uri[..MAX] }
}

fn route(engine: &EngineHandle, uri: &str) -> Response<Cow<'static, [u8]>> {
    if let Some((key, generation)) = parse_tile_uri(uri) {
        if uri.contains("fmt=rgba") {
            return match engine.tile_rgba(key.page, key.dpi, key.col, key.row, generation) {
                Ok(Some(image)) => rgba_response(image.width, image.height, image.data),
                Ok(None) => status_response(StatusCode::NO_CONTENT),
                Err(_) => status_response(StatusCode::INTERNAL_SERVER_ERROR),
            };
        }
        return match engine.tile_png(key.page, key.dpi, key.col, key.row, generation) {
            Ok(Some(png)) => png_response(png),
            // Stale generation or a key outside the page: nothing to draw yet.
            Ok(None) => status_response(StatusCode::NO_CONTENT),
            Err(_) => status_response(StatusCode::INTERNAL_SERVER_ERROR),
        };
    }
    if let Some((page, width)) = parse_thumb_uri(uri) {
        return match engine.thumbnail_png(page, width) {
            Ok(png) => png_response(png),
            Err(_) => status_response(StatusCode::INTERNAL_SERVER_ERROR),
        };
    }
    status_response(StatusCode::BAD_REQUEST)
}

fn parse_thumb_uri(uri: &str) -> Option<(usize, u32)> {
    let rest = uri
        .strip_prefix("http://ofdbox.localhost/")
        .or_else(|| uri.strip_prefix("ofdbox://localhost/"))
        .or_else(|| uri.strip_prefix("ofdbox://"))?;
    let rest = rest.strip_prefix("thumb/")?;
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let page = path.strip_suffix(".png")?.parse().ok()?;
    let width = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("w="))
        .and_then(|value| value.parse().ok())
        .unwrap_or(184);
    Some((page, width))
}

/// Start the reader window.
///
/// The mobile attribute exports this as the entry point the Android/iOS runtime calls; without it
/// the linker treats the whole app as dead code and the library links almost empty.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let engine = EngineHandle::spawn(None);
    engine.set_fonts(
        FONTS
            .iter()
            .map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec()))
            .collect(),
    );

    // Native shells do not offer a desktop/mobile choice: the target that compiled the app fixes
    // it. Inject the value before the frontend loads so the web build keeps its browser-driven
    // selection while native builds never guess from a user agent or a viewport size.
    #[cfg(desktop)]
    let native_shell = "desktop";
    #[cfg(mobile)]
    let native_shell = "mobile";

    tauri::Builder::default()
        .append_invoke_initialization_script(format!(
            "\n;window.__OFDBOX_NATIVE_SHELL__ = {native_shell:?};\n{LEGACY_SERVICE_WORKER_CLEANUP}"
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .manage(AppState { engine })
        .setup(|app| {
            // The desktop shell always fills the window. Keep a minimum that fits its rail and
            // toolbar; mobile ignores window metrics entirely.
            #[cfg(desktop)]
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_min_size(Some(tauri::LogicalSize::new(900.0, 600.0)));
                let _ = window.set_size(tauri::LogicalSize::new(1280.0, 860.0));
                let _ = window.center();
                let size = window
                    .inner_size()
                    .map(|s| (s.width, s.height))
                    .unwrap_or((0, 0));
                let scale = window.scale_factor().unwrap_or(1.0);
                eprintln!("[ofdbox] window inner={size:?} scale={scale}");
            }
            // `OFDBOX_SELFTEST_DOC=<path>` opens a document and exercises the protocol in-process,
            // so a blank page can be attributed to the engine, the transport or the UI.
            if let Some(path) = std::env::var_os("OFDBOX_SELFTEST_DOC") {
                let state = app.state::<AppState>();
                match state.engine.open_path(std::path::Path::new(&path), None) {
                    Ok(info) => eprintln!(
                        "[selftest] opened {} pages={} page0={:?}",
                        info.name,
                        info.page_count,
                        info.page_sizes_mm.first()
                    ),
                    Err(error) => eprintln!("[selftest] open failed: {error}"),
                }
                let generation = state.engine.generation();
                let uri = format!("http://ofdbox.localhost/tile/0/96/0/0.png?g={generation}");
                let response = respond(&state.engine, &uri);
                eprintln!(
                    "[selftest] {} -> {} bytes={}",
                    uri,
                    response.status(),
                    response.body().len()
                );
                let thumb = "http://ofdbox.localhost/thumb/0.png?w=184".to_string();
                let response = respond(&state.engine, &thumb);
                eprintln!(
                    "[selftest] {} -> {} bytes={}",
                    thumb,
                    response.status(),
                    response.body().len()
                );
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            open_document,
            clear_opened_cache,
            close_document,
            search,
            engine_stats,
            engine_generation,
            set_render_options,
            render_options,
            protocol_base,
            frontend_log,
            hit_test,
            selection,
            search_stream,
            cancel_search,
            missing_fonts,
            attachments,
            save_attachment,
            take_pending_open
        ])
        .register_uri_scheme_protocol("ofdbox", |ctx, request| {
            let state = ctx.app_handle().state::<AppState>();
            respond(&state.engine, &request.uri().to_string())
        })
        .run(tauri::generate_context!())
        .expect("failed to run OFDBox Reader");
}

#[cfg(test)]
mod tests {
    use super::{FONTS, document_name, percent_decode, saf_document_name};

    #[test]
    fn bundled_fonts_cover_latin_and_cjk_aliases() {
        let mut aliases = std::collections::HashSet::new();
        for (names, _) in FONTS {
            aliases.extend(names.split('\n'));
        }
        for wanted in [
            "Calibri",
            "Cambria",
            "Carlito",
            "宋体",
            "黑体",
            "Courier New",
        ] {
            assert!(aliases.contains(wanted), "missing font alias {wanted}");
        }
    }

    #[test]
    fn percent_decodes_uri_escapes() {
        assert_eq!(
            percent_decode("primary%3ADownload%2Freport.pdf"),
            "primary:Download/report.pdf"
        );
        assert_eq!(percent_decode("no-escapes.pdf"), "no-escapes.pdf");
        assert_eq!(percent_decode("bad%2"), "bad%2");
    }

    #[test]
    fn takes_the_last_segment_of_a_saf_id() {
        assert_eq!(
            saf_document_name(
                "content://com.android.externalstorage.documents/document/primary:Download/report.pdf"
            ),
            Some("report.pdf".to_owned())
        );
        assert_eq!(
            saf_document_name(
                "content://com.android.providers.downloads.documents/document/msf:1000000123"
            ),
            Some("1000000123".to_owned())
        );
    }

    #[test]
    fn names_paths_and_uris() {
        assert_eq!(document_name(r"D:\docs\合同.pdf"), "合同.pdf");
        assert_eq!(
            document_name(
                "content://com.android.externalstorage.documents/document/primary%3ADownload%2F%E5%90%88%E5%90%8C.pdf"
            ),
            "合同.pdf"
        );
    }

    #[test]
    fn opaque_android_ids_fall_back() {
        // The provider only hands out a numeric id, so there is no name to show.
        assert_eq!(
            document_name(
                "content://com.android.providers.downloads.documents/document/msf%3A1000000123"
            ),
            "document"
        );
    }
}
