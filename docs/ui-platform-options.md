# Mobile / cross-platform UI options (recorded discussion, 2026-11)

Status (2026-11): **decided**. The Dioxus frontends were removed; the iced desktop app is the
only shipped frontend for now, and web/mobile will be reimplemented later. This note keeps the
evaluated options and measurements behind that decision so the next frontend does not repeat the
investigation.

## Starting point (historical, before the decision)

- Android shipped as a WebView shell: `mobile/` used `dioxus`'s `mobile` feature, which maps to
  `dioxus-desktop` (tao + wry), i.e. the system WebView with Rust running natively. Pages were
  rendered by the native engine and handed to `<img>` as base64 `data:` URLs.
- The web build was Dioxus web (wasm) and could share tiles as blob URLs.
- The desktop had two implementations: a Dioxus/wry one (`ofdbox://` custom protocol) and an iced
  one (shared wgpu device, zero-copy textures).
- `ofdbox-reader-ui` held the shared Dioxus components, the reader state hook and the wasm tile
  queue, so the display logic lived in three places (UI crate, `ViewCore`, and the iced app).

## Measured bundle sizes (old web build)

| Asset | Size |
| --- | ---: |
| `ofdbox-reader-web_bg-*.wasm` (engine + Dioxus) | 5.13 MB |
| wasm-bindgen/Dioxus JS loader | 41 KB |
| CJK fonts (3 TTF, loaded on demand) | 8.34 MB |

Dropping Dioxus from the web build alone would have saved roughly 0.5-1 MB (10-20% of the wasm):
the engine (`vello_cpu`, layout, image decoders) dominates. The larger win is on mobile/desktop,
where a native shell needs no wasm at all.

## Option A - native + wgpu, offscreen rendering inside a WebView shell

Feasible: `reader-view`'s `WgpuRasterizer` is already offscreen (`WgpuTarget::from_pixels` ->
compute pass -> `read_rgba`), no window or surface needed. But the transport is the bottleneck.
Per-page cost estimates (7 Mpx page):

| Stage | Whole page | 512 px tile |
| --- | ---: | ---: |
| wgpu compute raster | 15-60 ms | 1-5 ms |
| readback (unified memory on mobile) | 10-30 ms | 1-2 ms |
| PNG encode | 80-250 ms | 3-8 ms |
| base64 (data-URL path only) | 40-100 ms | 1-2 ms |
| WebView decode + texture upload | 30-100 ms | 1-3 ms |

"wgpu offscreen + whole-page `data:` URL" lands around 175-540 ms per page, against ~200-400 ms
for the native CPU whole-page render: no win, likely a loss. Recorded conclusion: transport first,
GPU second; zero-copy is only possible when the UI renders on the same wgpu device (a native
renderer such as iced, not a WebView).

## Option B - Tauri 2 with hand-written HTML/CSS/JS

Tauri 2 supports Windows/macOS/Linux plus iOS 9+ and Android 7+ through the system WebView, with
hand-written HTML/JS as a supported configuration. It would give one UI codebase for browser,
desktop, Android and iOS, a native engine on mobile/desktop (no wasm), native threads, and binary
image transport through a custom protocol instead of base64. Costs: UI state moves to JS, two
engine bindings (wasm for the browser, Tauri commands/protocol for native), and iOS builds require
macOS + Xcode.

## Option C - keep Dioxus, switch the mobile renderer

Dioxus 0.7 advertises first-class Android/iOS and an experimental WGPU/Skia renderer (Blitz). It
would keep the RSX UI, but Blitz is experimental, supports a CSS subset, and has no JS `eval`
(which the mobile file picker relied on). Recorded as "watch, do not commit".

## Option D - other frameworks (for reference)

| Framework | Android | iOS | Notes |
| --- | --- | --- | --- |
| Slint | official | official | declarative `.slint` + Rust; mobile royalty-free license; renderers femtovg/Skia/software |
| Makepad | official | official | pure Rust, GPU-drawn, own DSL; small ecosystem, Chinese IME to verify |
| egui/eframe | official | no (needs custom glue) | immediate mode, good for tools |
| iced | no | no | desktop/web only (README) |
| Compose Multiplatform | official | official | Kotlin UI + Rust via FFI; most mature "one UI, both platforms" |

## Decision taken (2026-11)

1. **Dioxus removed**: the `web`, `mobile` and Dioxus `desktop` frontends and the shared
   `ofdbox-reader-ui` crate were deleted. The old UI was not kept (no CSS archive): it had no
   proper design pass, and the new desktop and mobile designs were made in a design tool.
2. **iced promoted**: the former `desktop-iced` prototype became the `desktop` crate and is the
   only shipped frontend. It already implements the new desktop design and owns the zero-copy wgpu
   path, which makes it the reference consumer for the display core.
3. **Web and mobile are deferred**. When they come back, the plan is to keep the display core
   (`ofdbox-reader-view`) authoritative and add a thin presenter per platform:
   - `ViewCore` owns state/layout/plans (`FramePlan`, `TileKey`), no UI toolkit types;
   - a `Presenter` maps tile keys to platform images (blob URL, custom protocol, texture);
   - non-Rust UI (Tauri HTML, Compose, SwiftUI) goes through a `cdylib` (uniffi or C ABI) rather
     than binding to Rust structs directly.

## Follow-up decision (2026-11): web + Tauri 2

The open questions below are answered: the browser build is a target after all, and the UI is
hand-written HTML/TS in a WebView (Tauri 2 on Android/iOS/desktop, a static site in the browser).
Mobile and PC share one UI with two shells (mobile sheets vs desktop toolbar/sidebar/status bar);
only the shell differs, the rendering path and the engine port are the same. Mobile ships first and
the iced PC app stays in service until the web PC build passes its parity checklist. The stack, the
two engine ports (wasm for the browser, native threads inside Tauri), the tile transport and the
phase plan are in `mobile-web-stack.md`.

## Open questions (historical)

- Is the browser build still a target after the rewrite (needs the wasm engine binding), or is
  "web" only the desktop build?
- Which framework for mobile: Tauri 2 + hand-written HTML (one UI, WebView) vs a native UI
  (Compose Multiplatform / SwiftUI + shared Rust engine)?
