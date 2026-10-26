use dioxus::prelude::*;

/// 左侧页码缩略图列表的 props。
#[derive(Props, Clone, PartialEq)]
pub struct ThumbnailListProps {
    /// 总页数。
    pub page_count: Signal<usize>,
    /// 当前页索引。
    pub current: Signal<usize>,
    /// 每页缩略图。
    pub thumbnails: Signal<Vec<Option<String>>>,
    /// 点击缩略图时回调页码。
    pub on_select: EventHandler<usize>,
    /// 列表滚动时请求补齐后续缩略图。
    pub on_load_more: EventHandler<()>,
}

/// 固定 A4 宽高比的竖向滚动缩略图列表。
#[component]
pub fn ThumbnailList(props: ThumbnailListProps) -> Element {
    let ThumbnailListProps {
        page_count,
        current,
        thumbnails,
        on_select,
        on_load_more,
    } = props;

    let count = (page_count)();
    let active = (current)();
    let thumbs = thumbnails.read();

    use_effect(move || {
        let active = (current)();
        spawn(async move {
            let _ = document::eval(&format!(
                "document.getElementById('ofd-thumb-{active}')?.scrollIntoView({{ block: 'nearest' }});"
            ))
            .await;
        });
    });

    rsx! {
        div { class: "page-list",
            onscroll: move |_| on_load_more.call(()),
            for index in 0..count {
                button {
                    id: "ofd-thumb-{index}",
                    class: if index == active { "thumb-item active" } else { "thumb-item" },
                    onclick: move |_| on_select.call(index),
                    div {
                        class: if thumbs.get(index).and_then(|slot| slot.as_ref()).is_some() { "thumb-frame loaded" } else { "thumb-frame" },
                        if let Some(url) = thumbs.get(index).and_then(|slot| slot.as_ref()) {
                            img { src: "{url}", alt: "第 {index + 1} 页" }
                        } else {
                            div { class: "thumb-placeholder", "{index + 1}" }
                        }
                    }
                    div { class: "thumb-label", "{index + 1}" }
                }
            }
        }
    }
}
