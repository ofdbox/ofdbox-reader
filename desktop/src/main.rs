mod app;
mod tiles;

use std::borrow::Cow;

use dioxus::LaunchBuilder;
use dioxus::desktop::wry::http::Response;
use dioxus::desktop::{Config, LogicalSize, WindowBuilder};

fn main() {
    // Dioxus makes the window always-on-top in debug builds, which hides
    // the system file dialog behind the app window.
    let window = WindowBuilder::new()
        .with_title("OFDBox Reader")
        .with_inner_size(LogicalSize::new(1280.0, 900.0))
        .with_always_on_top(false);

    // The display core serves tiles to the webview through a custom protocol:
    //   Windows:  http://ofdbox.localhost/tile/{page}/{dpi}/{col}/{row}.png?g={generation}
    //   other platforms: ofdbox://tile/{page}/{dpi}/{col}/{row}.png?g={generation}
    // (on Windows wry only intercepts `http://<scheme>.localhost`; see tiles.rs)
    let config =
        Config::new()
            .with_window(window)
            .with_custom_protocol("ofdbox", |_webview_id, request| {
                let uri = request.uri().to_string();
                match tiles::serve(&uri) {
                    Some(png) => Response::builder()
                        .status(200)
                        .header("Content-Type", "image/png")
                        // Tiles are content-addressed immutable resources, safe to cache for long.
                        .header("Cache-Control", "public, max-age=31536000, immutable")
                        .body(Cow::Owned(png))
                        .expect("valid tile response"),
                    None => Response::builder()
                        .status(404)
                        .header("Content-Type", "text/plain; charset=utf-8")
                        .body(Cow::Borrowed(&b"tile not found"[..]))
                        .expect("valid 404 response"),
                }
            });

    LaunchBuilder::desktop().with_cfg(config).launch(app::App);
}
