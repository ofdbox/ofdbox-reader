# desktop-iced

OFDBox Reader on **iced 0.14 + wgpu 27**, sharing iced's GPU device with folio's wgpu backend
(zero-copy: folio renders page tiles straight into textures that iced samples).

The existing `desktop` crate (Dioxus/wry) is left untouched; this is the native path.

## Status

Feature parity with the Dioxus desktop is in progress. Implemented so far:

| Feature | Notes |
|---|---|
| Open document | `Open file` button or CLI argument (`.ofd` / `.pdf` / `.docx` / `.md`) |
| Page navigation | previous/next, page indicator, Home/End |
| Zoom modes | 1:1, fit width, fit height, fit page, free zoom (±) |
| Continuous scrolling | stacked pages with gap, wheel scrolling, page jump |
| Tiled rendering | only visible tiles are rendered; textures are cached (96 MB LRU) |
| Thumbnails sidebar | generated on the document thread, click to jump |
| Outline sidebar | outline tree with indented titles |
| Attachments sidebar | list + save to disk |
| Search | query on the document thread, results list, click to jump (highlights pending) |
| Password dialog | encrypted documents prompt for the password (retry on wrong password) |
| Render backend toggle | GPU (folio wgpu) ↔ CPU (vello_cpu), per-page fallback to CPU |
| Theme | dark / light |
| Status bar | file, page, zoom, mode, page size, DPI, backend, parse time |

Pending: search highlights, text selection/copy, font loading dialog, settings dialog,
recent files / drag & drop, rotation, thumbnail virtualization for very long documents,
prefetching and off-thread tile rendering.

## Architecture

```text
UI thread (iced)                                  document thread
  App::update / App::view                              (owns ViewCore; not Send)
    ├─ plan.rs      layout + tile placements           ├─ open (with password)
    ├─ page_view.rs iced shader primitive              ├─ page parsing  -> Arc<Page>
    │    └─ folio WgpuBackend::render_region           ├─ outline / attachments
    └─ worker.rs commands ───────────────────────────▶ ├─ thumbnails (CPU raster)
                   ◀──────────────────── WorkerEvent   └─ search / save attachment
```

- The UI thread keeps a plain-data mirror of the view parameters (page sizes, zoom, mode,
  continuous, scroll, viewport, DPR) and computes layout/placements locally, so scrolling and
  zooming never wait on the document thread.
- Tiles are keyed by `TileKey(page, dpi, col, row)`: scrolling reuses every tile that is still
  visible and only renders new areas; the log line `tiles: rendered N, visible M, cached K`
  shows this (e.g. after scrolling: `rendered 4, visible 16, cached 16`).
- Tile textures are cached across zoom steps and pages (LRU with a 96 MB budget); they are
  dropped only when the document or the render backend changes.

## Run

```powershell
cargo run -p ofdbox-reader-desktop-iced
cargo run -p ofdbox-reader-desktop-iced -- path\to\document.ofd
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
| `Esc` | cancel password dialog |

## Measurements

Window 1200×860, `dev` profile, Multiple.ofd:

| Action | Result |
|---|---|
| First page, 12 visible tiles @217 DPI | 24 ms (GPU) |
| Scroll one viewport | 4 new tiles, 14 ms (12 tiles reused from cache) |
| Whole page, CPU backend | 159 ms for the same 12 tiles |

Wheel deltas are converted to 48 px scroll steps; scrolling is clamped to the document layout.
