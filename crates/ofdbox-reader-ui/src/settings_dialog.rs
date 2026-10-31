//! Settings dialog: rendering options.

use dioxus::prelude::*;

use crate::{CompactLevel, ReaderHandle};

/// Settings dialog.
#[component]
pub fn SettingsDialog(reader: ReaderHandle) -> Element {
    if !(reader.settings_open)() {
        return rsx! {};
    }
    let current = (reader.compact_level)();

    rsx! {
        div { class: "font-modal-backdrop",
            div { class: "font-modal settings-modal",
                h3 { "设置" }
                p { class: "settings-section", "渲染性能" }
                p { class: "settings-hint",
                    "场景压缩会减少每页的绘制对象，明显加快缩放和滚动。它只影响显示，不影响文本选择、搜索和导出。"
                }
                div { class: "settings-options",
                    for (level, title, description) in [
                        (CompactLevel::Off, "关闭压缩", "兼容性最好；每页按原始对象绘制，速度最慢。"),
                        (CompactLevel::Safe, "安全（默认）", "扁平化包裹层并合并不相交图形，渲染结果与原始场景像素一致。"),
                        (CompactLevel::Balanced, "均衡", "额外扁平化覆盖整页的裁剪层，通常像素一致，速度可提升数倍。"),
                        (CompactLevel::Aggressive, "激进", "额外合并相邻文本，速度最快，个别文档可能出现极轻微的锯齿差异。"),
                    ] {
                        label {
                            class: if current == level { "settings-option active" } else { "settings-option" },
                            input {
                                r#type: "radio",
                                name: "compact-level",
                                checked: current == level,
                                onchange: {
                                    let mut reader = reader;
                                    move |_| reader.set_compact_level(level)
                                },
                            }
                            span { class: "settings-option-title", "{title}" }
                            span { class: "settings-option-desc", "{description}" }
                        }
                    }
                }
                div { class: "font-modal-actions",
                    button {
                        class: "font-modal-primary",
                        onclick: move |_| {
                            let mut reader = reader;
                            reader.close_settings();
                        },
                        "关闭"
                    }
                }
            }
        }
    }
}
