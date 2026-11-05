# ofdbox-reader-view (display core)

English | [简体中文](README.zh-CN.md)

First-stage implementation that pulls "how document content is displayed" out of the UI
framework. The host UI only provides the drawable area and view parameters; the core
outputs "which tiles to draw this frame, what became dirty, and which overlays exist".

## Layers

```
UI (iced desktop app; future web / mobile frontends)
  │ set_viewport / set_zoom / set_mode / set_scroll / set_highlights
  ▼
ViewCore (pure logic: no IO, no JS, no GPU dependency)
  │ plan() → FramePlan { tiles, placements, overlays, dirty }
  ▼
Rasterizer (vello_cpu / wgpu)        TileCache (LRU)
  │ rasterize(page, TileView) → TileImage
  ▼
Presenter (wasm putImageData / per-tile PNG URL / native wgpu textures)
```

## Implemented (M0–M4)

| Stage | Scope | Status |
|---|---|---|
| M0 | `ViewCore`, display-mode/zoom math, `DocumentLayout`, `TileGrid`, `FramePlan/DirtySet`, unit tests | ✅ 36 tests |
| M1 | `ofdbox-folio-render::RenderRegion` (CPU region raster) + `CpuRasterizer` + `TileCache` LRU | ✅ includes pixel-level region consistency tests |
| M2 | `canvas2d` presenter (compiles on wasm), overlays (search highlight / selection), continuous and paged tile planning, thumbnails, headless frame composition | ✅ 41 tests |
| M3 | `WgpuRasterizer` (reuses the folio compute backend, external Device/Queue, region rendering, capability detection + CPU fallback) | ✅ validated in a separate workspace without tao: 0.165% CPU/GPU difference on vector pages (anti-aliasing), 0% on image pages (automatic fallback) |
| M4 | Desktop `ofdbox://tile/{page}/{dpi}/{col}/{row}.png?g={gen}` custom protocol + `TileService` + `webview_tiles()` | ✅ used by the former webviews; the iced desktop samples wgpu textures directly instead (no protocol, no readback) |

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

## Web build (wasm32, reference for a future frontend)

The Dioxus web frontend was removed in 2026-11; these notes are kept because the next web
frontend will work the same way: the display core runs in wasm on the main thread, `TileSource`
rasterizes visible tiles with the `vello_cpu` backend and the UI receives PNG blob URLs. Build
and runtime choices drive the frame cost:

- **SIMD128**: `.cargo/config.toml` sets `-C target-feature=+simd128` for
  `wasm32-unknown-unknown`. wasm without SIMD is about 3x slower than native for
  the software rasterizer; with SIMD it is within 1.1-1.5x. All evergreen
  browsers support wasm SIMD128 (Chrome 91+, Firefox 89+, Safari 16.4+); builds
  for older browsers need a separate non-SIMD artifact.
- **Frame budget**: the removed `web_tiles::step` rendered wanted tiles one at a time until a
  ~12 ms budget was spent, then continued on the next animation frame. A 512 px tile costs
  roughly 13-15 ms in wasm SIMD, so a viewport fills progressively instead of blocking the main
  thread for 100+ ms with a batch. Rendering tile-by-tile costs about 10-15% more total raster
  CPU than a union batch, which is traded for responsive frames.
- Whole-page images are only used for pages up to 3 Mpx (about A4 at 160 dpi,
  roughly 70-130 ms in wasm SIMD). Larger pages, such as newspaper pages at
  7+ Mpx, use progressive time-sliced tiles instead: one whole-page pass there
  would block the main thread for 0.5-1.1 s, while tiles keep every frame short.
- **Bounded page plan** (requirement for the new frontend): the plan must only contain pages
  near the viewport, and at most as many whole-page jobs as the image cache can hold. Planning
  more pages than the cache holds makes it evict a page that is still planned, so the next frame
  renders it again; on an 8-page newspaper OFD that surfaced as a multi-minute freeze when
  switching to fit-page. The removed `web_tiles` queue enforced this with `MAX_BLOB_PAGES = 6`.

## Known issues

1. **wgpu major version split**: the desktop app runs iced 0.14, which pins wgpu 27, so there
   `reader-view` builds its `wgpu27` backend and shares iced's device (zero-copy). The `wgpu30`
   feature remains available for a future shell that creates its own device and window.
2. **The wgpu backend needs compute**: the render pipeline is compute-based, so it requires
   Vulkan/Metal/DX12 (or WebGPU in a browser). There is no WebGL2 path; the `vello_cpu` backend
   remains the fallback, chosen per scene through `scene_supported_with`. Some scene features stay
   CPU-only: radial gradients, non-solid text fills/strokes and linear-gradient path fills (the
   compute shader approximates them with two stops and can drop a transformed/clipped fill
   entirely, which hid a newspaper banner), so those pages fall back to the CPU as a whole.
3. **The wasm presenters are unused**: `present::canvas2d` and the `canvas` feature still compile
   on wasm32, but no frontend consumes them since the Dioxus web build was removed (2026-11).
