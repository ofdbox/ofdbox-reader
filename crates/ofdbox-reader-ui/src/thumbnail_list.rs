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
    /// 可见范围变化时回调 `(first, last)`（含两端）。
    pub on_visible: EventHandler<(usize, usize)>,
    /// 组件挂载时回调（面板重新打开时用来重置后台任务标记）。
    pub on_mount: EventHandler<()>,
}

/// 跟踪侧栏里当前可见的缩略图范围。
///
/// 用长驻 eval 在 JS 侧监听滚动，rAF 合并后只在范围变化时回传；生成任务据此
/// 只做屏幕上看得见的那几页，而不是从头按页序补齐。
fn track_visible(on_visible: EventHandler<(usize, usize)>) {
    spawn(async move {
        let mut eval = document::eval(
            r#"const list = document.querySelector('.page-list');
if (!list) { dioxus.send(''); } else {
  let lastKey = '';
  const report = () => {
    const listRect = list.getBoundingClientRect();
    const items = list.children;
    let first = -1;
    let last = -1;
    for (let i = 0; i < items.length; i++) {
      const rect = items[i].getBoundingClientRect();
      if (rect.bottom > listRect.top && rect.top < listRect.bottom) {
        if (first < 0) first = i;
        last = i;
      }
    }
    if (first < 0) return;
    const key = `${first}-${last}`;
    if (key === lastKey) return;
    lastKey = key;
    dioxus.send(`${first} ${last}`);
  };
  list.addEventListener('scroll', () => requestAnimationFrame(report), { passive: true });
  new ResizeObserver(() => requestAnimationFrame(report)).observe(list);
  requestAnimationFrame(report);
}"#,
        );
        while let Ok(text) = eval.recv::<String>().await {
            let mut parts = text.split_whitespace();
            let (Some(first), Some(last)) = (parts.next(), parts.next()) else {
                continue;
            };
            if let (Ok(first), Ok(last)) = (first.parse::<usize>(), last.parse::<usize>()) {
                on_visible.call((first, last));
            }
        }
    });
}

/// 固定 A4 宽高比的竖向滚动缩略图列表。
#[component]
pub fn ThumbnailList(props: ThumbnailListProps) -> Element {
    let ThumbnailListProps {
        page_count,
        current,
        thumbnails,
        on_select,
        on_visible,
        on_mount,
    } = props;

    let count = (page_count)();
    let active = (current)();
    let thumbs = thumbnails.read();

    use_hook(move || {
        on_mount.call(());
        track_visible(on_visible)
    });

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
