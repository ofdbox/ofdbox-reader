use dioxus::prelude::*;
use ofdbox_reader_ui::{
    PageStage, ReaderHandle, ReaderStyles, ThumbnailList, ThumbnailOptions, use_reader,
};

const DESKTOP_THUMBNAIL_OPTIONS: ThumbnailOptions = ThumbnailOptions {
    max_dimension: 200,
    max_dpi: 30.0,
};

fn pick_and_open(mut reader: ReaderHandle) {
    let desktop = dioxus::desktop::window();
    let parent = desktop.window.clone();

    let path = rfd::FileDialog::new()
        .set_title("打开 OFD")
        .add_filter("OFD 文档", &["ofd"])
        .set_parent(&*parent)
        .pick_file();

    let Some(path) = path else {
        return;
    };

    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("未命名.ofd")
        .to_owned();

    match std::fs::read(&path) {
        Ok(bytes) => reader.open_bytes(name, bytes),
        Err(error) => reader.error.set(Some(format!("读取文件失败: {error}"))),
    }
}

/// 桌面版布局：左侧缩略图/页列表，右侧工具栏 + 页面。
#[component]
pub fn App() -> Element {
    let mut reader = use_reader();
    use_hook(move || {
        let mut reader = reader;
        reader.set_thumbnail_options(DESKTOP_THUMBNAIL_OPTIONS);
    });

    let count = (reader.page_count)();
    let current = (reader.current_page)();
    let file_name = (reader.file_name)();
    let error = (reader.error)();
    let loading = (reader.loading)();
    let url = (reader.page_url)();

    rsx! {
        ReaderStyles {}
        div { class: "reader desktop",
            aside { class: "sidebar",
                div { class: "brand", "OFDBox" }
                button {
                    class: "open-file",
                    onclick: move |_| pick_and_open(reader),
                    "打开 OFD"
                }
                if let Some(name) = file_name {
                    div { class: "file-name", title: "{name}", "{name}" }
                }
                ThumbnailList {
                    page_count: reader.page_count,
                    current: reader.current_page,
                    thumbnails: reader.thumbnails,
                    on_select: move |index| reader.go_to(index),
                }
            }
            main { class: "main",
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
                }
                PageStage { url, loading, error, empty: count == 0 }
            }
        }
    }
}
