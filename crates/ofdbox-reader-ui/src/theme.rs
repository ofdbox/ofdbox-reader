use dioxus::prelude::*;

/// Padding around the page area (`.stage`), in CSS px.
///
/// Tile rendering computes the visible area from the scroll position, so this padding must
/// match the CSS. Update this constant with the stylesheet; tests check they agree.
pub const STAGE_PAD: f64 = 20.0;

/// Gap between pages in continuous mode, in CSS px.
pub const PAGE_GAP: f64 = 16.0;

/// Vertical padding of `.page-column`, in CSS px.
pub const COLUMN_PAD: f64 = 16.0;

/// Global reader styles.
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
    transition: width 160ms ease, flex-basis 160ms ease;
}

.sidebar-header {
    display: flex;
    flex-direction: column;
    gap: 10px;
}

.sidebar-body {
    flex: 1;
    min-height: 0;
    display: flex;
    gap: 8px;
}

.tool-rail {
    flex: 0 0 40px;
    width: 40px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding-top: 2px;
}

.rail-button {
    width: 40px;
    height: 40px;
    padding: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border-color: transparent;
    color: var(--muted);
}

.rail-button:hover {
    color: var(--text);
    border-color: var(--line);
}

.rail-button.active {
    color: var(--text);
    background: var(--panel-2);
    border-color: var(--accent);
}

.function-panel {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
}

.panel-empty {
    padding: 12px 4px;
    color: var(--muted);
    font-size: 12px;
}

.function-panel .attach-body {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
}

.function-panel .attach-list,
.function-panel .outline-list {
    max-height: none;
    flex: 1;
    min-height: 0;
}

.function-panel .outline-list.nested {
    overflow: visible;
}
.panel-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 2px 2px 0;
    font-weight: 600;
}

.panel-close {
    width: 28px;
    height: 28px;
    padding: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border-color: transparent;
    color: var(--muted);
    font-size: 18px;
}

.panel-close:hover {
    color: var(--text);
    border-color: var(--line);
}

.sidebar.collapsed {
    width: 88px;
    flex: 0 0 88px;
    padding: 12px 8px;
}

.sidebar.collapsed .sidebar-header {
    width: 100%;
    align-items: center;
}

.sidebar.collapsed .sidebar-body {
    flex: 1;
    width: 100%;
    justify-content: center;
}

.sidebar.collapsed .tool-rail {
    flex: 0 0 40px;
    width: 40px;
}

.sidebar.collapsed .brand {
    font-size: 16px;
    letter-spacing: 0;
}

.sidebar.collapsed .open-file {
    width: 36px;
    height: 36px;
    padding: 0;
    font-size: 20px;
}

.open-plus {
    width: 36px;
    height: 36px;
    padding: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--accent);
    border-color: transparent;
    color: #0d1117;
    font-size: 20px;
    font-weight: 700;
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
    align-items: center;
    gap: 12px;
    padding: 2px 4px 8px 2px;
    scrollbar-width: thin;
}

.thumb-item {
    flex: 0 0 auto;
    box-sizing: border-box;
    width: 140px;
    max-width: 100%;
    padding: 0;
    border: 2px solid transparent;
    border-radius: 8px;
    background: transparent;
    text-align: center;
}

.thumb-item:hover {
    border-color: var(--line);
}

.thumb-item.active {
    border-color: var(--accent);
}

.thumb-frame {
    width: 100%;
    aspect-ratio: 210 / 297;
    display: flex;
    align-items: center;
    justify-content: center;
    overflow: hidden;
    background: #fff;
    border-radius: 4px;
    box-shadow: 0 3px 12px rgba(0, 0, 0, 0.35);
}

.thumb-frame.loaded {
    aspect-ratio: auto;
    display: block;
    background: transparent;
}

.thumb-frame img {
    display: block;
    width: 100%;
    height: auto;
    object-fit: contain;
    background: #fff;
}

.thumb-placeholder {
    color: #8a93a3;
    font-size: 12px;
}

.thumb-label {
    margin-top: 4px;
    color: var(--muted);
    font-size: 12px;
    font-variant-numeric: tabular-nums;
}

.thumb-item.active .thumb-label {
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
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 8px 12px;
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

.font-modal-backdrop {
    position: fixed;
    inset: 0;
    z-index: 1000;
    display: flex;
    align-items: center;
    justify-content: center;
    background: rgba(8, 10, 14, 0.62);
}

.font-modal {
    width: min(420px, calc(100vw - 32px));
    padding: 18px 20px;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 12px;
    box-shadow: 0 20px 60px rgba(0, 0, 0, 0.45);
}

.font-modal h3 {
    margin: 0 0 10px;
    font-size: 15px;
    font-weight: 600;
}

.font-modal p {
    margin: 0;
    color: var(--muted);
    font-size: 13px;
    line-height: 1.6;
}

.font-modal .password-input {
    width: 100%;
    box-sizing: border-box;
    margin: 8px 0 4px;
    padding: 8px 10px;
    border: 1px solid #c8c8c8;
    border-radius: 6px;
    font-size: 14px;
}

.font-modal-status {
    margin-top: 8px;
    color: var(--text);
}

.settings-section {
    margin: 14px 0 4px;
    color: var(--text);
    font-size: 13px;
    font-weight: 600;
}

.settings-hint {
    margin: 0 0 10px;
    color: var(--muted);
    font-size: 12px;
    line-height: 1.6;
}

.settings-options {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin-bottom: 14px;
}

.settings-option {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 8px 10px;
    border: 1px solid var(--line);
    border-radius: 8px;
    cursor: pointer;
}

.settings-option.active {
    border-color: #4a7dff;
    background: rgba(74, 125, 255, 0.08);
}

.settings-option-title {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    font-weight: 600;
}

.settings-option-desc {
    margin-left: 22px;
    color: var(--muted);
    font-size: 12px;
    line-height: 1.5;
}

.font-modal-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 18px;
}

.font-modal-actions button {
    padding: 7px 14px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--panel-2);
    color: var(--text);
    cursor: pointer;
}

.font-modal-actions .font-modal-primary {
    border-color: var(--accent);
    background: var(--accent);
    color: #08111f;
    font-weight: 600;
}

.stage {
    flex: 1;
    min-height: 0;
    overflow: auto;
    display: flex;
    align-items: flex-start;
    /* Center with child auto margins: when zoomed beyond the container both sides stay scrollable. */
    justify-content: flex-start;
    padding: 20px;
}

.page {
    display: block;
    /* Sized by the outer .page-wrap; the image fills the box (height:auto adds 1px). */
    width: 100%;
    max-width: none;
    height: 100%;
    background: #fff;
    box-shadow: 0 12px 40px rgba(0, 0, 0, 0.45);
}

/* Reading-mode buttons (toolbar). */
.toolbar-mode {
    min-width: 72px;
}

.toolbar-mode.active {
    border-color: var(--accent);
    color: var(--accent);
}

.page-column {
    display: flex;
    flex-direction: column;
    gap: 16px;
    width: 100%;
    padding: 16px 0;
    align-items: center;
}

.page-stack {
    margin: 0 auto;
}

.page-wrap {
    position: relative;
    display: inline-flex;
    /* Size comes from the reading-mode pixel values; a 100% limit here would break zoom-in. */
    margin: 0 auto;
}

/* Tile rendering: images laid out in the page box; images ignore pointer events. */
.page-wrap.tiled {
    background: #fff;
    box-shadow: 0 12px 40px rgba(0, 0, 0, 0.45);
    overflow: hidden;
}

.page-tile {
    position: absolute;
    display: block;
    pointer-events: none;
    user-select: none;
}

/* Pages not rendered yet in continuous mode: reserve space by page ratio to avoid jumps. */
.page-placeholder {
    margin: 0 auto;
    background: #fff;
    box-shadow: 0 12px 40px rgba(0, 0, 0, 0.45);
    opacity: 0.55;
}

.page-highlights {
    position: absolute;
    inset: 0;
    pointer-events: none;
}

.page-highlight {
    position: absolute;
    border-radius: 2px;
    background: rgba(91, 157, 255, 0.32);
}

.stage-card {
    margin: auto;
    max-width: 520px;
    padding: 18px 20px;
    border: 1px solid var(--line);
    border-radius: 12px;
    background: var(--panel);
    box-shadow: 0 14px 40px rgba(0, 0, 0, 0.4);
    text-align: left;
}

.stage-card-title {
    font-size: 14px;
    font-weight: 600;
    margin-bottom: 8px;
}

.stage-card-message {
    color: var(--danger);
    font-size: 13px;
    line-height: 1.6;
    white-space: pre-wrap;
    word-break: break-word;
}

.stage-card-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 16px;
}

.stage-card-primary {
    border-color: var(--accent);
    background: var(--accent);
    color: #08111f;
    font-weight: 600;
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

/* Loading overlay: covers the page area until the document and fonts are ready. */
.loading-overlay {
    position: fixed;
    inset: 0;
    z-index: 80;
    display: flex;
    align-items: center;
    justify-content: center;
    background: rgba(12, 15, 20, 0.55);
    backdrop-filter: blur(2px);
}

.loading-card {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 14px;
    padding: 26px 34px;
    border-radius: 14px;
    border: 1px solid var(--line);
    background: var(--panel);
    box-shadow: 0 18px 48px rgba(0, 0, 0, 0.45);
}

.loading-spinner {
    width: 34px;
    height: 34px;
    border-radius: 50%;
    border: 3px solid rgba(91, 157, 255, 0.25);
    border-top-color: var(--accent);
    animation: ofdbox-spin 0.9s linear infinite;
}

.loading-text {
    color: var(--text);
    font-size: 14px;
}

@keyframes ofdbox-spin {
    to {
        transform: rotate(360deg);
    }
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

.float-launcher {
    position: fixed;
    right: 20px;
    bottom: 20px;
    z-index: 60;
    display: inline-flex;
    align-items: center;
    gap: 7px;
    padding: 9px 14px;
    border-radius: 999px;
    background: var(--panel-2);
    border: 1px solid var(--line);
    color: var(--text);
    font-size: 13px;
    box-shadow: 0 10px 30px rgba(0, 0, 0, 0.42);
}

.float-launcher:hover {
    border-color: var(--accent);
}

.float-launcher.has-diagnostics {
    border-color: rgba(255, 122, 122, 0.55);
}

.float-badge {
    min-width: 17px;
    height: 17px;
    padding: 0 5px;
    border-radius: 9px;
    background: var(--danger);
    color: #1b1e24;
    font-size: 11px;
    font-weight: 700;
    line-height: 17px;
    text-align: center;
}

.floating-panel {
    position: fixed;
    top: 64px;
    right: 20px;
    z-index: 60;
    width: min(340px, calc(100vw - 32px));
    max-height: calc(100vh - 96px);
    display: flex;
    flex-direction: column;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 12px;
    box-shadow: 0 18px 48px rgba(0, 0, 0, 0.5);
    overflow: hidden;
}

.floating-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 10px 8px 14px;
    border-bottom: 1px solid var(--line);
    font-size: 13px;
    font-weight: 600;
}

.floating-body {
    display: flex;
    flex-direction: column;
    gap: 16px;
    padding: 12px 14px 16px;
    overflow-y: auto;
    scrollbar-width: thin;
}

.float-section {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
}

.float-section-title {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--muted);
    font-size: 12px;
    font-weight: 600;
}

.float-row {
    display: flex;
    gap: 6px;
}

.float-input {
    flex: 1;
    min-width: 0;
    padding: 6px 8px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--panel-2);
    color: var(--text);
    font: inherit;
    font-size: 12px;
}

.float-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
    font-size: 12px;
}

.float-grid label,
.float-grid .float-input {
    display: flex;
    flex-direction: column;
    gap: 4px;
    color: var(--muted);
}

.float-grid .float-input {
    flex: none;
    color: var(--text);
}

.float-hint {
    color: var(--muted);
    font-size: 12px;
}

.float-error {
    color: var(--danger);
    font-size: 12px;
    white-space: pre-wrap;
}

.float-pre {
    margin: 0;
    padding: 8px;
    max-height: 160px;
    overflow: auto;
    border-radius: 6px;
    background: var(--panel-2);
    color: var(--text);
    font-size: 12px;
    white-space: pre-wrap;
    word-break: break-all;
}

.hit-list {
    list-style: none;
    margin: 0;
    padding: 0;
    max-height: 170px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 2px;
    scrollbar-width: thin;
}

.hit-item {
    width: 100%;
    padding: 4px 6px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text);
    font-size: 12px;
    text-align: left;
}

.hit-item:hover {
    background: var(--panel-2);
    border-color: transparent;
}

.diag-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-height: 190px;
    overflow-y: auto;
    scrollbar-width: thin;
}

.diag-item {
    padding: 6px 8px;
    border-radius: 6px;
    border: 1px solid rgba(255, 122, 122, 0.3);
    background: rgba(255, 122, 122, 0.08);
    color: #ffb9b9;
    font-size: 12px;
    line-height: 1.5;
    word-break: break-word;
}

.attach-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
    max-height: 200px;
    overflow-y: auto;
    scrollbar-width: thin;
}

.attach-item {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 6px;
    border-radius: 6px;
    background: var(--panel-2);
    font-size: 12px;
}

.attach-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}

.attach-meta {
    flex: 0 0 auto;
    color: var(--muted);
    font-size: 11px;
}

.attach-save {
    flex: 0 0 auto;
    padding: 2px 8px;
    border-radius: 5px;
    font-size: 11px;
}

.float-badge.neutral {
    background: var(--panel-2);
    color: var(--muted);
    border: 1px solid var(--line);
}
.outline-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
    max-height: 240px;
    overflow-y: auto;
    scrollbar-width: thin;
}

.outline-list.nested {
    max-height: none;
    overflow: visible;
    margin-left: 10px;
    padding-left: 8px;
    border-left: 1px solid var(--line);
}

.outline-item {
    width: 100%;
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 8px;
    padding: 4px 6px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text);
    font-size: 12px;
    text-align: left;
}

.outline-item:hover {
    background: var(--panel-2);
    border-color: transparent;
}

.outline-item.active {
    background: rgba(91, 157, 255, 0.14);
    color: var(--accent);
}

.outline-title {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}

.outline-page {
    flex: 0 0 auto;
    color: var(--muted);
    font-size: 11px;
    font-variant-numeric: tabular-nums;
}
"#;

/// Inject the reader styles.
#[component]
pub fn ReaderStyles() -> Element {
    rsx! {
        style { dangerous_inner_html: READER_CSS }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_constants_match_css() {
        // Tile rendering uses these values for the visible area; a mismatch drops edge-row tiles.
        assert!(
            READER_CSS.contains(&format!("padding: {STAGE_PAD}px")),
            "stage padding"
        );
        assert!(
            READER_CSS.contains(&format!("gap: {PAGE_GAP}px")),
            "page gap"
        );
        assert!(
            READER_CSS.contains(&format!("padding: {COLUMN_PAD}px 0")),
            "page-column padding"
        );
    }
}
