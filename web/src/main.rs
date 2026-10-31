mod app;
mod remote_fonts;

use log::Level;

fn log_level_from_url() -> Option<Level> {
    let search = web_sys::window()
        .and_then(|window| window.location().search().ok())
        .unwrap_or_default();

    for pair in search.trim_start_matches('?').split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };

        if key != "log" && key != "log_level" {
            continue;
        }

        return match value.to_ascii_lowercase().as_str() {
            "off" => None,
            "error" => Some(Level::Error),
            "warn" => Some(Level::Warn),
            "info" => Some(Level::Info),
            "debug" => Some(Level::Debug),
            "trace" => Some(Level::Trace),
            _ => Some(Level::Warn),
        };
    }

    Some(Level::Warn)
}

fn main() {
    // A wasm crash only logs `unreachable`; install a hook first to print panic location and message.
    console_error_panic_hook::set_once();

    if let Some(level) = log_level_from_url() {
        let _ = console_log::init_with_level(level);
    }

    dioxus::launch(app::App);
}
