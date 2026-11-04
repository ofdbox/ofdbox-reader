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
| `ofdbox-reader-view` | 4262 | Display core, UI-framework agnostic: `ViewCore` (view params -> `FramePlan`, overlays, scroll/hit positions), `layout::DocumentLayout` (continuous page slots), `tiles` (`TileKey`, `TILE_PX`, ranges), `raster` (`CpuRasterizer` over folio, optional `wgpu` 30/27 backend), `present` (`TileSource` rasterize + cache + PNG service, URL builders, wasm `canvas2d`), `pipeline` + `plan_scheduler` (native async render service), `cache`, `compose` (frame composition + PNG encode). | `ofdbox-folio`, `ofdbox-reader-core`, `png`, optional `wgpu`/`wgpu27` |
| `ofdbox-reader-cli` | 826 | `ofdbox` batch conversion CLI (documents to PNG) built directly on the folio facade. | `ofdbox-folio`, `clap`, `png` |
| `desktop` | 5105 | The desktop application: iced 0.14 + wgpu 27, shares iced's device with folio's wgpu backend (`page_view` shader primitive, zero-copy `WgpuTarget::from_texture`), overlay WGSL for search/selection, `worker` on a document thread, `ui` design tokens, `plan` for layout/placements. | `iced`, `ofdbox-folio` (`gpu27`), `ofdbox-reader-core`, `ofdbox-reader-view` (`wgpu27`, `render-service`) |

## Engine crates (sibling repo `ofdbox-folio`)

| Crate | Lines | Responsibility |
| --- | ---: | --- |
| `ofdbox-folio-ir` | 4732 | Flow IR, Fixed IR, reader contracts (`Page`, `Scene`, `Element`, text/path/image, selection/search types). |
| `ofdbox-folio-ofd` | 5825 | OFD <-> Fixed IR adapter (package parsing, page sizes, font references; uses `ofdbox-core`/`ofdbox-crypto` from crates.io). |
| `ofdbox-folio-pdf` | 4372 | PDF <-> Fixed IR adapter. |
| `ofdbox-folio-docx` | 5476 | DOCX <-> Flow IR adapter. |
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
  ofdbox-reader-view ──────────┘   │   └────────────► ofd / pdf / docx / markdown
          ▲                        └────────────────► service (native threaded) + fonts
          │
       desktop (iced 0.14 + wgpu 27)
```

Cross-repo: `ofdbox-reader` consumes `ofdbox-folio` by path; `ofdbox-folio-ofd` consumes the
published `ofdbox-core`/`ofdbox-crypto`/`ofdbox-algo` crates from crates.io (a local `[patch]`
is commented out in the reader workspace manifest, because mixing a local `ofdbox-core` with the
registry `ofdbox-algo`/`ofdbox-crypto` breaks trait identity with E0053).

## Feature wiring

| Feature | Where | Effect |
| --- | --- | --- |
| `ofd`, `pdf`, `docx`, `layout`, `cpu` | reader workspace pins `ofdbox-folio` with these | all format adapters + layout + CPU renderer are always available to the reader crates |
| `wgpu30` / `wgpu27` | `ofdbox-reader-view` | forwards to folio `gpu30` / `gpu27`, adds the matching `wgpu` dependency; enable only one (folio raises `compile_error!` when both are on). The desktop app uses `wgpu27` because iced 0.14 pins that major version and the device is shared |
| `render-service` | `ofdbox-reader-view` | forwards to folio `threaded-render`; enables `pipeline` + `plan_scheduler` (native async render service); `compile_error!` on wasm32 |
| `canvas` | `ofdbox-reader-view` | wasm-only `Canvas2dPresenter` (`putImageData` path); currently unused (no wasm frontend) |

## Platform matrix

| Target | Frontend | Path to pixels |
| --- | --- | --- |
| Desktop | `desktop` (iced) | folio wgpu backend renders into textures shared with iced's device (zero-copy); `render-service` previews on the same device |
| Browser (wasm32) | - | not implemented; `reader-view` keeps its wasm code paths, but no crate consumes them right now |
| Android / iOS | - | not implemented; planned as a later frontend (see `docs/ui-platform-options.md`) |

## Layering notes (what is clean, what still leaks)

1. **Clean**: `reader-view` is genuinely framework-free - `ViewCore`, `FramePlan`, `TileKey`,
   `Rasterizer` and `TileSource` do not mention any UI toolkit. A new UI (Tauri HTML, Slint,
   Compose, winit) can consume it directly.
2. **Clean**: rasterization is abstracted by `Rasterizer`, with `CpuRasterizer`, `WgpuRasterizer`
   and `tiny-skia` behind features; the CPU fallback is per-scene (`scene_supported_with`).
3. **Remaining duplication**: the desktop app keeps its own mirror of the view state
   (`current`, `zoom`, `mode`, `continuous`, `scroll`, `layout`, `placements`) and computes
   layout/placements in `plan.rs` instead of using `ViewCore`'s setters and
   `ViewCore::plan() -> FramePlan`. Unifying the two is the next step: it removes one copy of the
   layout math and one copy of the state machine.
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

## Change history

- 2026-11: the Dioxus frontends (`web`, `mobile`, the Dioxus `desktop`) and the shared
  `ofdbox-reader-ui` crate were removed. The iced prototype, formerly `desktop-iced`, was promoted
  to the `desktop` crate and is now the only shipped frontend. Web and mobile are to be
  reimplemented later; see `docs/ui-platform-options.md` for the evaluated options.
