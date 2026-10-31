mod app;
mod tiles;

use std::borrow::Cow;

use dioxus::LaunchBuilder;
use dioxus::desktop::wry::http::Response;
use dioxus::desktop::{Config, LogicalSize, WindowBuilder};

fn main() {
    // Dioxus 在 debug 构建里默认把窗口设为 always-on-top，
    // 这会导致系统文件选择对话框被压在应用窗口后面。
    let window = WindowBuilder::new()
        .with_title("OFDBox Reader")
        .with_inner_size(LogicalSize::new(1280.0, 900.0))
        .with_always_on_top(false);

    // 显示核心的 tile 通过自定义协议提供给 webview：
    //   Windows:  http://ofdbox.localhost/tile/{page}/{dpi}/{col}/{row}.png?g={generation}
    //   其他平台: ofdbox://tile/{page}/{dpi}/{col}/{row}.png?g={generation}
    // （Windows 上 wry 只拦截 `http://<scheme>.localhost` 形式，见 tiles.rs。）
    let config =
        Config::new()
            .with_window(window)
            .with_custom_protocol("ofdbox", |_webview_id, request| {
                let uri = request.uri().to_string();
                match tiles::serve(&uri) {
                    Some(png) => Response::builder()
                        .status(200)
                        .header("Content-Type", "image/png")
                        // tile 是内容寻址的不可变资源，可长缓存。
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
