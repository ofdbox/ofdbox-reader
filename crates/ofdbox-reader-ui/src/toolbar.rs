//! Top toolbar: page turning, display mode, zoom and continuous-scroll toggle.
//!
//! Shared by desktop and web so both button sets stay consistent.

use dioxus::prelude::*;

use crate::ReaderHandle;
use crate::use_reader::DisplayMode;

/// Reader toolbar.
#[component]
pub fn ReaderToolbar(reader: ReaderHandle) -> Element {
    let count = (reader.page_count)();
    let current = (reader.current_page)();
    let zoom = (reader.zoom)();
    let mode = (reader.mode)();
    let continuous = (reader.continuous)();

    rsx! {
        div { class: "toolbar",
            button {
                disabled: current == 0,
                onclick: move |_| reader.step(-1),
                "上一页"
            }
            span { class: "page-indicator", "{current + 1} / {count}" }
            button {
                disabled: count == 0 || current + 1 >= count,
                onclick: move |_| reader.step(1),
                "下一页"
            }
            span { class: "toolbar-sep" }
            for (mode_option, label) in [
                (DisplayMode::ActualSize, "1:1 实际大小"),
                (DisplayMode::FitWidth, "↔ 自适应宽度"),
                (DisplayMode::FitHeight, "↕ 自适应高度"),
                (DisplayMode::FitPage, "⤢ 自适应页面"),
            ] {
                button {
                    class: if mode == mode_option { "toolbar-mode active" } else { "toolbar-mode" },
                    disabled: count == 0,
                    onclick: move |_| reader.set_mode(mode_option),
                    "{label}"
                }
            }
            span { class: "toolbar-sep" }
            button {
                disabled: count == 0,
                onclick: move |_| reader.zoom_out(),
                "－"
            }
            span { class: "page-indicator", "{(zoom * 100.0).round() as i64}%" }
            button {
                disabled: count == 0,
                onclick: move |_| reader.zoom_in(),
                "＋"
            }
            button {
                disabled: count == 0,
                onclick: move |_| reader.toggle_continuous(),
                if continuous { "单页视图" } else { "连续滚动" }
            }
            button {
                onclick: move |_| reader.open_settings(),
                "设置"
            }
        }
    }
}
