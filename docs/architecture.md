# Reader architecture: crates, layering and platform wiring

Snapshot of `ofdbox-reader` (2026-11). Line counts are `src/**/*.rs` lines at that time and are
only meant to show scale.

## Workspace layout

`ofdbox-reader` members: `crates/*`, `desktop`.
Default members (what a root `cargo build`/`cargo test` touches): `ofdbox-reader-core`,
`ofdbox-reader-view`, `ofdbox-reader-cli`, `desktop`.

| Crate | Lines | Responsibility | Depends on |
| --- | ---: | --- | --- |
| `ofdbox-reader-core` | 1358 | Document session: open bytes (password, local/fallback fonts, font policy), page count/sizes, outline, attachments, text, hit test, selection, search, thumbnails, `page_plan`, whole-page render to `RenderedPage` (`data_url()`). `ReaderDocument` = full API, `ReaderSession` = current page + DPI + render caches. | `ofdbox-folio`, `base64`, `png` |
| `ofdbox-reader-view` | 4300 | Display core, UI-framework agnostic: `DisplayState` (plain `Send` view state - viewport, DPR, zoom, mode, scroll, overlays - and `plan() -> FramePlan`), `ViewCore` (document session + compaction/plan caches + `DisplayState`), `layout::DocumentLayout` (continuous page slots), `tiles` (`TileKey`, `TILE_PX`, ranges), `raster` (`CpuRasterizer` over folio, optional `wgpu` 30/27 backend), `present` (`TileSource` rasterize + cache + PNG service, URL builders, wasm `canvas2d`), `pipeline` + `plan_scheduler` (native async render service), `cache`, `compose` (frame composition + PNG encode). | `ofdbox-folio`, `ofdbox-reader-core`, `png`, optional `wgpu`/`wgpu27` |
| `ofdbox-reader-cli` | 826 | `ofdbox` batch conversion CLI (documents to PNG) built directly on the folio facade. | `ofdbox-folio`, `clap`, `png` |
| `desktop` | 5000 | The desktop application: iced 0.14 + wgpu 27. The UI thread owns `DisplayState` and draws `FramePlan` placements; tiles are rendered by folio's wgpu backend into textures shared with iced's device (`page_view` shader primitive, zero-copy `WgpuTarget::from_texture`), overlay WGSL for search/selection. `worker` keeps `ViewCore` on a document thread (parsing, plans, outline, search, selection), `ui` holds the design tokens. | `iced`, `ofdbox-folio` (`gpu27`), `ofdbox-reader-core`, `ofdbox-reader-view` (`wgpu27`, `render-service`) |

## Engine crates (sibling repo `ofdbox-folio`)

| Crate | Lines | Responsibility |
| --- | ---: | --- |
| `ofdbox-folio-ir` | 4732 | Flow IR, Fixed IR, reader contracts (`Page`, `Scene`, `Element`, text/path/image, selection/search types). |
| `ofdbox-folio-ofd` | 5825 | OFD <-> Fixed IR adapter (package parsing, page sizes, font references; uses `ofdbox-core`/`ofdbox-crypto` from crates.io). |
| `ofdbox-folio-pdf` | 4372 | PDF <-> Fixed IR adapter. |
| `ofdbox-folio-docx` | 5476 | DOCX <-> Flow IR adapter. |
| `ofdbox-folio-pptx` | 7000+ | PPTX -> Composed IR adapter (slides, layouts, masters, themes, shapes, tables, charts). |
| `ofdbox-folio-markdown` | 1132 | Markdown -> Flow IR. |
| `ofdbox-folio-layout` | 4762 | One-way typesetting: Flow IR -> Fixed IR (pagination). |
| `ofdbox-folio-render` | 9528 | Fixed IR -> bitmaps: `vello_cpu` CPU backend, optional wgpu compute backend (30 and 27), optional tiny-skia; glyph atlases, image decode caches, `CacheBudget`. |
| `ofdbox-folio` | 3546 | Facade: format probing, `Document` reader with byte-budget page cache, native `service` (threaded render pipeline), `fonts`, re-exports of the crates above. |

## Dependency graph

```
     ofdbox-reader-cli
              |
  ofdbox-reader-core ────► ofdbox-folio (facade) ──► ir
          ▲                    │   │    │   │         layout ──► ir
          │                    │   │    │   └────────► render ──► ir  (vello_cpu / wgpu / tiny-skia)
  ofdbox-reader-view ──────────┘   │   └────────────► ofd / pdf / docx / pptx / markdown
          ▲                        └────────────────► service (native threaded) + fonts
          │
       desktop (iced 0.14 + wgpu 27)
```

Cross-repo: `ofdbox-reader` consumes the published `ofdbox-folio` crates from crates.io
(`0.5.0`, including PPTX support and reusable GPU tile capture); `ofdbox-folio-ofd` consumes the
published `ofdbox-core`/`ofdbox-crypto`/`ofdbox-algo` crates from crates.io (a local `[patch]`
is commented out in the reader workspace manifest, because mixing a local `ofdbox-core` with the
registry `ofdbox-algo`/`ofdbox-crypto` breaks trait identity with E0053).

## Feature wiring

| Feature | Where | Effect |
| --- | --- | --- |
| `ofd`, `pdf`, `docx`, `pptx`, `markdown`, `layout`, `cpu` | reader workspace pins `ofdbox-folio` with these | all format adapters + layout + CPU renderer are always available to the reader crates |
| `wgpu30` / `wgpu27` | `ofdbox-reader-view` | forwards to folio `gpu30` / `gpu27`, adds the matching `wgpu` dependency; enable only one (folio raises `compile_error!` when both are on). The desktop app uses `wgpu27` because iced 0.14 pins that major version and the device is shared |
| `render-service` | `ofdbox-reader-view` | forwards to folio `threaded-render`; enables `pipeline` + `plan_scheduler` (native async render service); `compile_error!` on wasm32 |
| `canvas` | `ofdbox-reader-view` | wasm-only `Canvas2dPresenter` (`putImageData` path); currently unused (no wasm frontend) |

Markdown has no content signature, so it cannot be auto-detected: `reader-core` opens it only
when the caller passes `OpenHints { format: Some(SourceFormat::Markdown), base_dir: .. }`, and
the desktop derives both from the file name (extension `md` / `markdown`, file's directory as the
base for relative images). Everything after opening goes through the same Flow IR layout, page
planning and rendering as DOCX.

## Platform matrix

| Target | Frontend | Path to pixels |
| --- | --- | --- |
| Desktop | `desktop` (iced) | folio wgpu backend renders into textures shared with iced's device (zero-copy); `render-service` previews on the same device |
| Browser (wasm32) | - | not implemented; planned as one web UI (mobile + PC shells) over a wasm port of the display core (see `docs/mobile-web-stack.md`) |
| Desktop (Tauri 2) | - | not implemented; planned as the same web UI over a native engine port, CPU tiles over a custom protocol (see `docs/mobile-web-stack.md`) |
| Android / iOS | - | not implemented; planned as the same web UI inside Tauri 2 over the native engine port (see `docs/mobile-web-stack.md`) |

## Layering notes (what is clean, what still leaks)

1. **Clean**: `reader-view` is genuinely framework-free - `DisplayState`, `ViewCore`, `FramePlan`,
   `TileKey`, `Rasterizer` and `TileSource` do not mention any UI toolkit. A new UI (Tauri HTML,
   Slint, Compose, winit) can consume it directly.
2. **Clean**: rasterization is abstracted by `Rasterizer`, with `CpuRasterizer`, `WgpuRasterizer`
   and `tiny-skia` behind features; the CPU fallback is per-scene (`scene_supported_with`).
3. **Clean**: `DisplayState` is `Send` and owns every view parameter, the layout cache and the
   frame plan. The iced app holds it on the UI thread (its former `plan.rs` mirror is gone) while
   `ViewCore` keeps only the document session and its caches on the worker thread; `ViewCore`
   still combines both for single-threaded hosts and tests.
4. **Transport is still a `TileKey` -> image concern**: the desktop resolves tiles through its
   shared wgpu context; a future frontend needs the same job behind a small presenter trait, so
   that each platform only maps keys to its own image resources.

## Where a new frontend should plug in

- **Preferred**: `ofdbox-reader-view` - `ViewCore` for state/plans/overlays plus a presenter for
  tiles, so the new UI gets streaming tiles, bounded caches and the same layout math as desktop.
- **Simplest**: `ofdbox-reader-core` (`ReaderSession`) - whole-page `RenderedPage` only; fine for
  a first prototype, but it repeats the whole-page data-URL problem that made large pages heavy.
- **Recommended boundary for a non-Rust UI** (Tauri, Compose, SwiftUI): a thin `cdylib`
  (uniffi or C ABI) over `reader-core` + `reader-view`, exposing open/search/outline/attachments
  plus `plan(view)` and `tile(key) -> bytes`; the UI layer then stays replaceable.
- **Chosen for the web frontends**: the same idea, split in two - a wasm-bindgen port for the
  browser and a Tauri command/custom-protocol port for the packaged app, both over `reader-view`.
  The DOM frontend consumes page geometry plus tiles by key instead of `FramePlan` (the browser
  compositor owns scrolling); see `docs/mobile-web-stack.md`.

## Change history

- 2026-11: web frontends are planned for **both mobile and PC** as one UI with two shells, over a
  wasm port (browser) and a native engine port (Tauri 2); iced stays the current PC app until the
  new build passes parity. See `docs/mobile-web-stack.md`.
- 2026-11: the Dioxus frontends (`web`, `mobile`, the Dioxus `desktop`) and the shared
  `ofdbox-reader-ui` crate were removed. The iced prototype, formerly `desktop-iced`, was promoted
  to the `desktop` crate and is now the only shipped frontend. Web and mobile are to be
  reimplemented later; see `docs/ui-platform-options.md` for the evaluated options.
- 2026-11: `ViewCore` was split into `DisplayState` (plain `Send` view state + frame planning) and
  the document/session half. The desktop app now owns `DisplayState` on the UI thread and its
  local `plan.rs` mirror (state fields, layout and placements) was deleted, so the layout math and
  the state machine exist once.
