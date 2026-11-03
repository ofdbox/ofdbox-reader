# desktop-iced

OFDBox Reader on **iced 0.14 + wgpu 27**, sharing iced's GPU device with folio's wgpu backend
(zero-copy: folio renders page tiles straight into textures that iced samples).

The existing `desktop` crate (Dioxus/wry) is left untouched; this is the native path.

## Status

Feature parity with the Dioxus desktop is complete for the main reader flows:

| Feature | Notes |
|---|---|
| Open document | `Open` button, CLI argument, or recent list (`.ofd` / `.pdf` / `.docx` / `.md`) |
| Recent documents | sidebar tab, persisted to `%APPDATA%/ofdbox-reader/recent.txt`, clear button |
| Page navigation | previous/next, page indicator, Home/End |
| Zoom modes | 1:1, fit width, fit height, fit page, free zoom (±) |
| Continuous scrolling | stacked pages with gap, wheel scrolling, page jump |
| Tiled rendering | only visible tiles are rendered; textures cached (96 MB LRU) |
| Thumbnails sidebar | generated on the document thread, click to jump |
| Outline sidebar | outline tree with indented titles, click to jump |
| Attachments sidebar | list, open in the default application, save to disk |
| Search + highlights | query on the document thread, results list, yellow highlight quads on the page |
| Text selection + copy | drag to select, blue highlight quads, floating card with copy (Ctrl+C) |
| Password dialog | encrypted documents prompt for the password (retry on wrong password) |
| Font loading dialog | shown when the document reports missing fonts; pick `.ttf`/`.otf`/`.ttc` files, re-renders |
| Settings dialog | scene compaction level (off / safe / balanced / aggressive) |
| Render backend toggle | GPU (folio wgpu) ↔ CPU (vello_cpu), per-page fallback to CPU |
| Theme | dark / light |
| Status bar | file, page, zoom, mode, page size, DPI, backend, compaction, parse time, selection |

Not ported on purpose: the Dioxus floating panel's diagnostics/cross-page selection debug
sections and the Dioxus-specific web tile protocol. Thumbnail virtualization, prefetching and
off-thread tile rendering are performance follow-ups, not missing features.

Note: the OFD text layer produced by the converter stores one character per text item, so
multi-character search only matches inside a single item for those documents. The Dioxus version
behaves the same; fixing it belongs to the document front end (folio), not to this UI.
Selection text is normalized (per-glyph lines are joined) before preview and copy.

## Folio render pipeline integration (previews)

The interactive page stays on the zero-copy tile path (folio's wgpu backend rendering into
iced's device). In addition, the reader now consumes folio's asynchronous render pipeline
service (`feature = "render-service"` on `ofdbox-reader-view`):

- previews render on iced's wgpu device (shared context, no second device);
- current page preview is requested with `PipelinePriority::High` and the next page with
  `Low` (prefetch);
- every page change bumps a generation and calls `cancel_before`, so stale snapshots/renders
  are dropped instead of painted;
- back-pressure is surfaced in the status bar (`preview queue is full`);
- frames arrive as straight-alpha RGBA and are uploaded into an iced texture that is drawn
  underneath the tiles (`--preview-only` renders just the preview for inspection).

Findings while wiring this up:

1. Tile origins are supported upstream now (`PipelineRequest::origin_px`, folio `e924825`), so
   the viewport can move onto the pipeline. The remaining requirement is rendering into a
   caller-provided device/texture to keep the zero-copy path (the pipeline currently returns
   RGBA through a readback).
2. Previews render into a texture on iced's own device with **fit-to-target**: `PagePipeline::new`
   publishes the wgpu context built from iced's device (`WgpuContext::from_device_queue`), the
   document worker opens the pipeline with `PipelineService::open_path_with_shared_context` and
   requests `PipelineService::request_fit_to_target` (`PipelineEvent::Target`). folio scales and
   centers the page inside the `WgpuTarget`; the event reports `origin_px` + `dpi`, which the UI
   converts into a texture UV sub-rect (`page.wgsl` samples it). There is **no CPU readback and
   no second GPU device**.
3. The RGBA/CPU backend remains as a fallback when the shared context is not ready yet
   (`OFDBOX_PREVIEW_CPU=1` forces it); the worker then derives a DPI that fills the target.
4. folio's fit requests for bitmaps (`PipelineService::request_fit`) are available but not used
   yet; thumbnails still render through the CPU rasterizer.

### Viewport tiles: benchmark and decision

The viewport can also be rendered through the pipeline into caller-provided targets
(`--pipeline-tiles`): folio renders each `TileKey` into a `WgpuTarget` on the shared device and the
UI only samples the textures. Benchmark (`crates/ofdbox-reader-view/examples/tile_pipeline_bench.rs`,
dev profile, same device, 6 visible tiles):

| Document / DPI | direct (warm) | pipeline first tile | pipeline all tiles |
|---|---|---|---|
| Multiple page 0 @144 | 4.24 ms | 1.55 ms | 4.61 ms |
| newspaper page 0 @96 | 8.11 ms | 1.81 ms | 29.08 ms |

Cold numbers are worse for the pipeline because it opens a **second document instance** and parses
the page snapshot in its worker (Multiple: direct 10.0 ms vs pipeline 103.7 ms; newspaper: direct
63.6 ms vs pipeline 167.2 ms).

Decision: **the interactive viewport stays on the direct zero-copy path by default.** The
pipeline path is kept behind `--pipeline-tiles` for experiments and for cases where UI-thread
blocking matters more than latency; it falls back to direct rendering if a tile request fails.
Previews (fit-to-target) remain on the pipeline.

Open documents now also reset the pipeline service: previews/tiles never render the previous
document's pages after switching files.

## Architecture

```text
UI thread (iced)                                  document thread
  App::update / App::view                              (owns ViewCore; not Send)
    ├─ plan.rs      layout + tile placements           ├─ open (with password)
    ├─ page_view.rs iced shader primitive              ├─ page parsing  -> Arc<Scene>
    │    ├─ folio WgpuBackend::render_region           ├─ outline / attachments
    │    ├─ overlay pipeline (search/selection)        ├─ thumbnails (CPU raster)
    │    └─ pointer events -> page millimetres         ├─ search + highlight rects
    └─ worker.rs commands ───────────────────────────▶ ├─ hit test / selection
                   ◀──────────────────── WorkerEvent   └─ fonts / compaction / open attachment
```

- The UI thread keeps a plain-data mirror of the view parameters (page sizes, zoom, mode,
  continuous, scroll, viewport, DPR) and computes layout/placements locally, so scrolling and
  zooming never wait on the document thread.
- Tiles are keyed by `TileKey(page, dpi, col, row)`: scrolling reuses every tile that is still
  visible and only renders new areas; the log line `tiles: rendered N, visible M, cached K`
  shows this (e.g. after scrolling: `rendered 4, visible 16, cached 16`).
- Highlight rectangles come from `ViewCore::search_with_highlights` (page millimetres) and are
  converted to NDC quads on the UI thread, then drawn by a small overlay pipeline on top of the
  tiles.
- Pointer events from the shader widget are converted to page millimetres inside `PageScene`;
  the worker turns them into `TextPosition`s (`hit_test`) and selection text/rects.

## Run

```powershell
cargo run -p ofdbox-reader-desktop-iced
cargo run -p ofdbox-reader-desktop-iced -- path\to\document.ofd
# developer/test flags:
cargo run -p ofdbox-reader-desktop-iced -- path\to\document.ofd --search 国 --tab search
cargo run -p ofdbox-reader-desktop-iced -- path\to\document.ofd --settings
cargo run -p ofdbox-reader-desktop-iced -- --tab recent
cargo run -p ofdbox-reader-desktop-iced -- path\to\document.ofd --fonts
cargo run -p ofdbox-reader-desktop-iced -- path\to\document.ofd --preview-only
cargo run -p ofdbox-reader-desktop-iced -- path\to\document.ofd --pipeline-tiles
# diagnostics: wgpu/iced logs; force CPU previews instead of the shared GPU device
$env:OFDBOX_LOG = "info"; $env:OFDBOX_PREVIEW_CPU = "1"
```

## Keyboard shortcuts

| Key | Action |
|---|---|
| `←` / `PageUp` | previous page (or page up in continuous mode) |
| `→` / `PageDown` / `Space` | next page (or page down in continuous mode) |
| `Home` / `End` | first / last page |
| `+` / `-` | zoom in / out |
| `0` | actual size (1:1) |
| `f` | fit width |
| `p` | fit page |
| `c` | toggle continuous scrolling |
| `o` | open file dialog |
| `Ctrl+C` | copy the selected text |
| `Esc` | close password dialog |

## Measurements

Window 1200×860, `dev` profile:

| Action | Result |
|---|---|
| First page, 12 visible tiles @217 DPI (Multiple.ofd) | 24 ms (GPU) |
| Scroll one viewport | 4 new tiles, 14 ms (12 tiles reused from cache) |
| Whole page, CPU backend | 159 ms for the same 12 tiles |
| Search `国` on the newspaper (8 pages) | 407 highlight rects on page 1, drawn as overlay quads |
| Page preview (fit-to-target, zero-copy on iced's device) | rendered by the pipeline worker, sampled via UV sub-rect, no readback |
| Drag-select 4 characters + Ctrl+C | selection painted, clipboard contains `近平发表` |
