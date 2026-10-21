use dioxus::prelude::*;

/// 阅读器全局样式。
pub const READER_CSS: &str = r#"
:root {
    color-scheme: dark;
    --bg: #1b1e24;
    --panel: #23272f;
    --panel-2: #2b3039;
    --line: #363c47;
    --text: #e8eaed;
    --muted: #9aa3b2;
    --accent: #5b9dff;
    --danger: #ff7a7a;
}

html, body, #main {
    height: 100%;
    margin: 0;
}

body {
    overflow: hidden;
    background: var(--bg);
    color: var(--text);
    font-family: system-ui, -apple-system, "Segoe UI", "Noto Sans SC", sans-serif;
}

button {
    font: inherit;
    color: inherit;
    background: var(--panel-2);
    border: 1px solid var(--line);
    border-radius: 8px;
    padding: 7px 12px;
    cursor: pointer;
}

button:hover {
    border-color: var(--accent);
}

button:disabled {
    opacity: 0.45;
    cursor: default;
}

.reader {
    height: 100%;
    min-height: 0;
    display: flex;
    box-sizing: border-box;
}

.reader.desktop {
    flex-direction: row;
}

.sidebar {
    width: 260px;
    flex: 0 0 260px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 16px;
    background: var(--panel);
    border-right: 1px solid var(--line);
    min-height: 0;
}

.brand {
    font-size: 20px;
    font-weight: 700;
    letter-spacing: 0.02em;
}

.file-name,
.mobile-file {
    color: var(--muted);
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}

.open-file {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 8px 12px;
    border-radius: 8px;
    background: var(--accent);
    color: #0d1117;
    font-weight: 600;
    cursor: pointer;
    user-select: none;
}

.page-list {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 4px;
}

.page-item {
    text-align: left;
    background: transparent;
    border-color: transparent;
    color: var(--muted);
}

.page-item.active {
    background: var(--panel-2);
    border-color: var(--accent);
    color: var(--text);
}

.main {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
}

.toolbar {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 10px 16px;
    background: var(--panel);
    border-bottom: 1px solid var(--line);
}

.page-indicator {
    min-width: 96px;
    text-align: center;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
}

.font-status {
    max-width: 360px;
    overflow: hidden;
    color: var(--muted);
    font-size: 12px;
    text-overflow: ellipsis;
    white-space: nowrap;
}

.stage {
    flex: 1;
    min-height: 0;
    overflow: auto;
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding: 20px;
}

.page {
    display: block;
    max-width: 100%;
    height: auto;
    background: #fff;
    box-shadow: 0 12px 40px rgba(0, 0, 0, 0.45);
}

.stage-message {
    margin: auto;
    color: var(--muted);
    font-size: 14px;
}

.stage-message.error {
    color: var(--danger);
    white-space: pre-wrap;
    max-width: 720px;
    text-align: center;
}

.reader.mobile {
    flex-direction: column;
    height: 100dvh;
    padding-top: max(env(safe-area-inset-top, 0px), 32px);
    padding-bottom: max(env(safe-area-inset-bottom, 0px), 12px);
    padding-left: env(safe-area-inset-left, 0px);
    padding-right: env(safe-area-inset-right, 0px);
}

.mobile-top,
.mobile-bottom {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 14px;
    background: var(--panel);
    border-color: var(--line);
}

.mobile-top {
    border-bottom: 1px solid var(--line);
}

.mobile-bottom {
    border-top: 1px solid var(--line);
}

.mobile-top .open-file {
    padding: 6px 12px;
}

.mobile-file {
    padding: 0 14px 8px;
}

.reader.mobile .stage {
    padding: 8px;
    align-items: center;
}
"#;

/// 注入阅读器样式。
#[component]
pub fn ReaderStyles() -> Element {
    rsx! {
        style { dangerous_inner_html: READER_CSS }
    }
}
