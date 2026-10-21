mod app;

use dioxus::LaunchBuilder;
use dioxus::desktop::{Config, LogicalSize, WindowBuilder};

fn main() {
    // Dioxus 在 debug 构建里默认把窗口设为 always-on-top，
    // 这会导致系统文件选择对话框被压在应用窗口后面。
    let window = WindowBuilder::new()
        .with_title("OFDBox Reader")
        .with_inner_size(LogicalSize::new(1280.0, 900.0))
        .with_always_on_top(false);

    LaunchBuilder::desktop()
        .with_cfg(Config::new().with_window(window))
        .launch(app::App);
}
