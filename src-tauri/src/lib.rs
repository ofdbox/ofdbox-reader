//! OFDBox Reader shell: Tauri 2 commands and the `ofdbox://` pixel transport.
//!
//! The UI never receives document bytes from the shell. It asks for metadata through
//! commands and for pixels through the custom protocol:
//!
//! - `GET {base}/tile/{page}/{dpi}/{col}/{row}.png?g={generation}` → PNG tile
//! - `GET {base}/thumb/{page}.png?w={width}` → PNG thumbnail
//!
//! `base` is platform specific; the UI asks [`protocol_base`] once at startup. All engine work
//! happens on the document thread behind [`EngineHandle`].

use std::borrow::Cow;
use std::path::Path;

use ofdbox_reader_engine::{DocInfo, EngineError, EngineHandle, EngineStats, SearchHit};
use ofdbox_reader_view::parse_tile_uri;
use tauri::http::{Response, StatusCode, header};
use tauri::{Manager, State};

/// Fonts bundled with the app (Noto GB2312 subsets, SIL OFL 1.1; see ui/public/fonts/OFL.txt).
const FONTS: &[(&str, &[u8])] = &[
    (
        "ofdbox-hei-gb2312.ttf",
        include_bytes!("../../ui/public/fonts/ofdbox-hei-gb2312.ttf"),
    ),
    (
        "ofdbox-kai-gb2312.ttf",
        include_bytes!("../../ui/public/fonts/ofdbox-kai-gb2312.ttf"),
    ),
    (
        "ofdbox-song-gb2312.ttf",
        include_bytes!("../../ui/public/fonts/ofdbox-song-gb2312.ttf"),
    ),
];

/// Shared engine handle: one document per window.
struct AppState {
    engine: EngineHandle,
}

#[tauri::command]
async fn open_document(
    state: State<'_, AppState>,
    path: String,
    password: Option<String>,
) -> Result<DocInfo, EngineError> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.open_path(Path::new(&path), password))
        .await
        .map_err(|error| EngineError::new("engine", error.to_string()))?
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

#[tauri::command]
fn engine_stats(state: State<'_, AppState>) -> EngineStats {
    state.engine.stats()
}

#[tauri::command]
fn engine_generation(state: State<'_, AppState>) -> u64 {
    state.engine.generation()
}

/// Base URL the WebView must use for the custom protocol (platform specific).
#[tauri::command]
fn protocol_base() -> &'static str {
    if cfg!(windows) {
        "http://ofdbox.localhost"
    } else {
        "ofdbox://localhost"
    }
}

fn png_response(bytes: Vec<u8>) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .header(header::CONTENT_TYPE, "image/png")
        .header(header::CACHE_CONTROL, "no-store")
        // The WebView origin (`http://tauri.localhost`) differs from the protocol origin, so
        // the fetch is cross-origin: without this header the browser drops every tile.
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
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
    if std::env::var_os("OFDBOX_PROTOCOL_LOG").is_some() {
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
pub fn run() {
    let engine = EngineHandle::spawn(None);
    engine.set_fonts(
        FONTS
            .iter()
            .map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec()))
            .collect(),
    );

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState { engine })
        .setup(|app| {
            // The mobile shell is designed for a phone-shaped viewport; size the window like one
            // and keep it inside that range instead of relying on the config being rebuilt.
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_min_size(Some(tauri::LogicalSize::new(360.0, 640.0)));
                let _ = window.set_max_size(Some(tauri::LogicalSize::new(480.0, 1000.0)));
                let _ = window.set_size(tauri::LogicalSize::new(420.0, 900.0));
                let _ = window.center();
                let size = window.inner_size().map(|s| (s.width, s.height)).unwrap_or((0, 0));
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
                let thumb = format!("http://ofdbox.localhost/thumb/0.png?w=184");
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
            close_document,
            search,
            engine_stats,
            engine_generation,
            protocol_base
        ])
        .register_uri_scheme_protocol("ofdbox", |ctx, request| {
            let state = ctx.app_handle().state::<AppState>();
            respond(&state.engine, &request.uri().to_string())
        })
        .run(tauri::generate_context!())
        .expect("failed to run OFDBox Reader");
}
