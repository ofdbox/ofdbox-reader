use dioxus::prelude::*;

/// Props of the left page-thumbnail list.
#[derive(Props, Clone, PartialEq)]
pub struct ThumbnailListProps {
    /// Page count.
    pub page_count: Signal<usize>,
    /// Current page index.
    pub current: Signal<usize>,
    /// Thumbnail per page.
    pub thumbnails: Signal<Vec<Option<String>>>,
    /// Called with the page number when a thumbnail is clicked.
    pub on_select: EventHandler<usize>,
    /// Called with `(first, last)` when the visible range changes (inclusive).
    pub on_visible: EventHandler<(usize, usize)>,
    /// Called when the component mounts (resets the worker flag when the panel reopens).
    pub on_mount: EventHandler<()>,
}

/// Track the thumbnail range visible in the sidebar.
///
/// A long-lived eval watches scrolling in JS and reports after rAF merging only when the range
/// changes, so generation only covers on-screen pages instead of backfilling in page order.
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

/// Vertically scrolling thumbnail list with a fixed A4 aspect ratio.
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
