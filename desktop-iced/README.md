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
| Tiled rendering | only visible tiles are rendered; textures cached (96 MB LRU) |
| Thumbnails sidebar | generated on the document thread, click to jump |
| Outline sidebar | outline tree with indented titles |
| Attachments sidebar | list + save to disk |
| Search + highlights | query on the document thread, results list, yellow highlight quads on the page |
| Password dialog | encrypted documents prompt for the password (retry on wrong password) |
| Font loading dialog | shown when the document reports missing fonts; pick `.ttf`/`.otf`/`.ttc` files, re-renders |
| Settings dialog | scene compaction level (off / safe / balanced / aggressive) |
| Render backend toggle | GPU (folio wgpu) ↔ CPU (vello_cpu), per-page fallback to CPU |
| Theme | dark / light |
| Status bar | file, page, zoom, mode, page size, DPI, backend, compaction, parse time |

Pending: text selection/copy, attachment viewing (open in external app), recent files / drag & drop,
thumbnail virtualization for very long documents, prefetching and off-thread tile rendering.

Note: the OFD text layer produced by the converter stores one character per text item, so
multi-character search only matches inside a single item for those documents. The Dioxus version
behaves the same; fixing it belongs to the document front end (folio), not to this UI.

## Architecture

```text
UI thread (iced)                                  document thread
  App::update / App::view                              (owns ViewCore; not Send)
    ├─ plan.rs      layout + tile placements           ├─ open (with password)
    ├─ page_view.rs iced shader primitive              ├─ page parsing  -> Arc<Scene>
    │    ├─ folio WgpuBackend::render_region           ├─ outline / attachments
    │    └─ overlay pipeline (search/selection)        ├─ thumbnails (CPU raster)
    └─ worker.rs commands ───────────────────────────▶ ├─ search + highlight rects
                   ◀──────────────────── WorkerEvent   └─ fonts / compaction / save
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

## Run

```powershell
cargo run -p ofdbox-reader-desktop-iced
cargo run -p ofdbox-reader-desktop-iced -- path\to\document.ofd
# developer/test flags:
cargo run -p ofdbox-reader-desktop-iced -- path\to\document.ofd --search 国 --tab search
cargo run -p ofdbox-reader-desktop-iced -- path\to\document.ofd --settings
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
| `Esc` | close password dialog |

## Measurements

Window 1200×860, `dev` profile, Multiple.ofd:

| Action | Result |
|---|---|
| First page, 12 visible tiles @217 DPI | 24 ms (GPU) |
| Scroll one viewport | 4 new tiles, 14 ms (12 tiles reused from cache) |
| Whole page, CPU backend | 159 ms for the same 12 tiles |
| Search `国` on the newspaper (8 pages) | 407 highlight rects on page 1, drawn as overlay quads |

Wheel deltas are converted to 48 px scroll steps; scrolling is clamped to the document layout.
