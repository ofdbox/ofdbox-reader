# ofdbox-reader-view (display core)

English | [简体中文](README.zh-CN.md)

First-stage implementation that pulls "how document content is displayed" out of the UI
framework. The host UI only provides the drawable area and view parameters; the core
outputs "which tiles to draw this frame, what became dirty, and which overlays exist".

## Layers

```
UI (web / desktop-webview / future native)
  │ set_viewport / set_zoom / set_mode / set_scroll / set_highlights
  ▼
ViewCore (pure logic: no IO, no JS, no GPU dependency)
  │ plan() → FramePlan { tiles, placements, overlays, dirty }
  ▼
Rasterizer (vello_cpu / wgpu)        TileCache (LRU)
  │ rasterize(page, TileView) → TileImage
  ▼
Presenter (canvas2d / desktop custom protocol / future native texture)
```

## Implemented (M0–M4)

| Stage | Scope | Status |
|---|---|---|
| M0 | `ViewCore`, display-mode/zoom math, `DocumentLayout`, `TileGrid`, `FramePlan/DirtySet`, unit tests | ✅ 36 tests |
| M1 | `ofdbox-folio-render::RenderRegion` (CPU region raster) + `CpuRasterizer` + `TileCache` LRU | ✅ includes pixel-level region consistency tests |
| M2 | `canvas2d` presenter (compiles on wasm), overlays (search highlight / selection), continuous and paged tile planning, thumbnails, headless frame composition | ✅ 41 tests |
| M3 | `WgpuRasterizer` (reuses the folio compute backend, external Device/Queue, region rendering, capability detection + CPU fallback) | ✅ validated in a separate workspace without tao: 0.165% CPU/GPU difference on vector pages (anti-aliasing), 0% on image pages (automatic fallback) |
| M4 | Desktop `ofdbox://tile/{page}/{dpi}/{col}/{row}.png?g={gen}` custom protocol + `TileService` + `webview_tiles()` | ✅ desktop builds; page-stage UI migration still pending |

## Usage

```rust
use ofdbox_reader_view::{DisplayMode, TileSource, compose_png};

let mut source = TileSource::new(96 * 1024 * 1024);
source.open_bytes(bytes)?;
let core = source.core_mut();
core.set_viewport((1280.0, 900.0), 1.0);   // CSS size + devicePixelRatio
core.set_mode(DisplayMode::FitWidth);
let frame = source.plan_frame()?;           // missing tiles are rasterized here
let png = compose_png(&frame.plan, source.cache_mut())?;
```

Command-line check (writes a frame image):

```text
cargo run -p ofdbox-reader-view --example render_frame -- <doc.ofd> out.png [zoom]
```

Plan pipeline and shared image budget (native):

- `ViewCore::page_plan(page)` returns an `Arc<RenderPlan>` built from the same
  session that owns the parsed `Document`; nothing renders from a page path.
- `PagePreviewService` (with `render-service`) schedules those plans and, on the
  shared wgpu context, renders viewport tiles into caller-provided `WgpuTarget`s.
- `CpuRasterizer::with_shared_budget`, `WgpuRasterizer::with_device_queue_and_budget`
  and `PagePreviewService::new_with_shared_context_and_budget` all charge their
  decoded images to `shared_image_budget()` (a process-wide `CacheBudget`,
  256 MiB by default), so previews, viewport tiles and the CPU fallback stay
  within one decoded-image limit.
- `ViewCore::prefetch(page)` warms the page parse, compaction and plan caches;
  `ViewCore::has_page_plan(page)` tells whether rendering a page still needs a
  parse. Page parsing dominates first-visit latency (5–200 ms for OFD/PDF pages,
  while compaction and plan building take about 1–2 ms) and must run on the
  session thread, so the desktop worker prefetches one page per idle slice
  (`PREFETCH_RADIUS = 2`, ahead first, after 250 ms without input) and parses
  page 0 immediately after opening, to hide the parse behind reading time.
- The desktop worker also creates the preview renderer while the UI is still
  opening and pays the renderer's lazy device warm-up with one hidden `8×8`
  render (about 10–17 ms, its events are not forwarded to the UI). On a
  text/path document this moves the first visible tile from ~143 ms to ~4 ms;
  image-heavy first pages still pay the page's own image decode (~80 ms for
  10 MiB of images), which is content work rather than renderer start-up.
- `examples/scroll_bench.rs` scrolls pages through the plan pipeline and prints
  per-page render/first-tile/prefetch timings, the decoded-image memory curve,
  the process working-set curve and folio's parse counters (one document open,
  one parse per page). Pass `--cold` to build plans on the scroll path for
  comparison; on a 10-page image PDF the prefetched run is ~3.4× cheaper per
  page (first tile drops from 8–186 ms to 1–12 ms). A 30-page run shows the
  working set staying flat (~230–235 MiB in the benchmark process) while the
  decoded-image budget plateaus at 56.6 MiB / 256 MiB.

```text
cargo run -q -p ofdbox-reader-view --features "wgpu27,render-service" --release \
  --example scroll_bench -- <document> [first-page] [page-count] [dpi] [viewport-w] [viewport-h] [--cold]
```

Custom protocol (desktop):

```rust
// registered in desktop/src/main.rs:
Config::new().with_custom_protocol("ofdbox", |_id, request| { ... })
// after opening a document, desktop/src/tiles.rs serves PNGs by URL
```

## Web build (wasm32)

The web build runs the display core in wasm on the main thread: `TileSource`
rasterizes visible tiles with the `vello_cpu` backend and the UI receives PNG
blob URLs. Build and runtime choices drive the frame cost:

- **SIMD128**: `.cargo/config.toml` sets `-C target-feature=+simd128` for
  `wasm32-unknown-unknown`. wasm without SIMD is about 3x slower than native for
  the software rasterizer; with SIMD it is within 1.1-1.5x. All evergreen
  browsers support wasm SIMD128 (Chrome 91+, Firefox 89+, Safari 16.4+); builds
  for older browsers need a separate non-SIMD artifact.
- **Frame budget**: `web_tiles::step` renders wanted tiles one at a time until a
  ~12 ms budget is spent and continues on the next animation frame. A 512 px
  tile costs roughly 13-15 ms in wasm SIMD, so a viewport fills progressively
  instead of blocking the main thread for 100+ ms with a batch. Rendering
  tile-by-tile costs about 10-15% more total raster CPU than a union batch,
  which is traded for responsive frames.
- Whole-page images are only used for pages up to 3 Mpx (about A4 at 160 dpi,
  roughly 70-130 ms in wasm SIMD). Larger pages, such as newspaper pages at
  7+ Mpx, use progressive time-sliced tiles instead: one whole-page pass there
  would block the main thread for 0.5-1.1 s, while tiles keep every frame short.
- **Bounded page plan**: the plan only contains pages near the viewport and at
  most `web_tiles::MAX_BLOB_PAGES` whole-page jobs. Planning more pages than the
  blob cache holds makes the cache evict a page that is still planned, so the
  next frame renders it again; on an 8-page newspaper OFD that surfaced as a
  multi-minute freeze when switching to fit-page (fit-page makes every page
  visible) and as a stutter in fit-width.

## Known issues

1. **wgpu 30 conflicts with dioxus-desktop (tao/webview2) over the windows crate version**:
   tao depends on `windows ^0.61`, while the dx12 backend of wgpu-hal 30 needs
   `windows ^0.62`; `gpu-allocator`'s `>=0.53,<=0.62` resolves to 0.61 in the same
   workspace lock, which makes the wgpu-hal dx12 code fail to compile with type mismatches.
   - Wgpu region rasterization was validated in a separate workspace without tao:
     0.165% difference from CPU on vector pages (anti-aliasing only), 0% on image pages
     (automatic CPU fallback).
   - Stage one (web / desktop webview) keeps vello_cpu; stage two native (winit, no tao)
     can enable wgpu directly, or temporarily patch `gpu-allocator` to a vendored
     version pinned to `windows = "0.62"`.
2. **The web wgpu backend is WebGPU-only**: the current compute pipeline requires WebGPU;
   WebGL2 has no compute support, so the web build keeps the vello_cpu baseline and treats
   wgpu as progressive enhancement.
3. **UI wiring is not finished**: `PageStage` still renders `<img data:...>`; the next step
   is to switch the page area to `<img>` tiles assembled from `webview_tiles(&plan)`
   (desktop protocol images) or to `Canvas2dPresenter`.
