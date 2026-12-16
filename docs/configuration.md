# Configuration

OFDBox Reader reads memory-related settings from a small ini file at startup and lets
environment variables override individual values. Changes take effect the next time the
reader starts.

## File location

1. `OFDBOX_CONFIG` environment variable, if set (full path to the file).
2. `%APPDATA%\ofdbox-reader\config.ini` on Windows.
3. `$XDG_CONFIG_HOME/ofdbox-reader/config.ini` (or `~/.config/ofdbox-reader/config.ini`).

The file is optional; missing values keep their defaults. Format:

```ini
# Page cache of the document engine (MB)
page_cache_mb = 64
# Shared decoded-image budget for previews, tiles and thumbnails (MB)
image_cache_mb = 256
# GPU tile texture cache of the page view (MB)
tile_cache_mb = 48
# Whole-page previews kept on each side of the current page
preview_pages = 1
# Decoded scenes kept on each side of the current page
scene_pages = 1
# Extra thumbnail rows kept decoded above/below the sidebar viewport
thumbnail_buffer_rows = 8
```

`#` and `;` start comments. Unknown keys and malformed lines are ignored. Values are
clamped to safe ranges (for example `image_cache_mb` to 32–4096 and `preview_pages`
to 0–3).

## PDF backend

PDF documents are read with folio's lazy `hayro-syntax` source. The reader compiles that
source in unconditionally and does not ship the `lopdf` reader; `hayro-syntax` needs
Rust 1.92.

```powershell
cargo run -p ofdbox-reader-cli -- convert --to png input.pdf
```

| Variable | Meaning |
|---|---|
| `OFDBOX_PDF_MMAP=0` | Disable mmap for local PDFs (mmap is on by default) |

The hayro source does not populate PDF outlines or attachments yet: folio's PDF adapter
returns empty lists for both, so those sidebar panels stay empty for PDF documents. The
outline round-trip tests in `ofdbox-reader-cli` are ignored for that reason.

The mmap path is used by `Document::open_path`; in-memory inputs still use a
byte buffer. The mapped file must not be modified while the document is open.

## Environment overrides

| Variable | Field |
|---|---|
| `OFDBOX_PAGE_CACHE_MB` | `page_cache_mb` |
| `OFDBOX_IMAGE_CACHE_MB` | `image_cache_mb` |
| `OFDBOX_TILE_CACHE_MB` | `tile_cache_mb` |
| `OFDBOX_PREVIEW_PAGES` | `preview_pages` |
| `OFDBOX_SCENE_PAGES` | `scene_pages` |
| `OFDBOX_THUMBNAIL_ROWS` | `thumbnail_buffer_rows` |

## Preferences dialog

The app's `偏好设置` dialog edits the same values:

- `压缩级别`: segmented control (关闭 / 安全 / 均衡 / 激进); the description below the
  control explains the selected level.
- `渲染模式`: GPU or CPU rasterizer.
- `内存策略`: presets (低内存 / 均衡 / 高性能). `自定义…` expands per-value steppers for
  page cache, image budget, tile cache, preview/scene radius and thumbnail rows.
- `主题`: light or dark.

`保存并应用` writes the memory values to the configuration file. The tile texture budget
and the preview/scene/thumbnail retention windows apply immediately; the page and
decoded-image caches are fixed while a document is open and take effect after restarting
the reader (or reopening the document after a restart). The other options apply to the
current session.

## Memory profiles

Approximate starting points (measured with the release build, 1400×900 viewport):

| Profile | `page_cache_mb` | `image_cache_mb` | `tile_cache_mb` | Behaviour |
|---|---|---|---|---|
| Low memory | 16 | 64 | 16 | lower resident memory, more re-parsing/re-decoding when scrolling back |
| Balanced (default) | 64 | 256 | 48 | current defaults |
| Fast paging | 128 | 512 | 96 | fewer re-parses, higher memory use |

`preview_pages`, `scene_pages` and `thumbnail_buffer_rows` only affect the UI-side
caches; the defaults (1 / 1 / 8) already keep memory independent of the document
length.

## Example: low memory mode

```powershell
$env:OFDBOX_PAGE_CACHE_MB = "32"
$env:OFDBOX_IMAGE_CACHE_MB = "128"
$env:OFDBOX_TILE_CACHE_MB = "24"
cd D:\OFDBox-Workspace\ofdbox-reader
cargo run -p ofdbox-reader-desktop --release
```

or persist the same values in `%APPDATA%\ofdbox-reader\config.ini`.
