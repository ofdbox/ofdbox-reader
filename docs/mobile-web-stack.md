# Web frontends (mobile + desktop): stack, architecture and plan

Status: **agreed** (2026-11-22). This note supersedes the "open questions" at the end of
`ui-platform-options.md`: mobile **and** PC are to be rebuilt on **one web UI**
(Vite + TypeScript + Svelte 5) with **two engine ports** (wasm in the browser, native threads in
**Tauri 2**), so the browser build and the packaged app come from the same source tree. The two
targets differ only in the UI shell; rendering, document handling and the engine port are the same
code.

Priority: **mobile first (P0)**, PC web/Tauri second (P2). The current PC application
(`desktop/`, iced 0.14) is not touched by this plan and stays in service until the web PC build
passes the parity checklist in §3.5. It remains the reference consumer of the display core and the
place where new engine behaviour is prototyped.

## 1. Targets and non-goals

| Target | Priority | Artifact | Engine | Shell |
| --- | --- | --- | --- | --- |
| Web (mobile) | P0 | static site (`ui/dist`) + wasm | wasm32 in a Web Worker | mobile |
| Android | P0 | APK/AAB via Tauri 2 | native Rust worker thread | mobile |
| Web (PC) | P2 | same `ui/dist` bundle | wasm32 in a Web Worker | desktop |
| Windows/macOS/Linux | P2 | Tauri 2 app | native Rust worker thread | desktop |
| iOS | P3 (phase 8) | IPA via Tauri 2 | native Rust worker thread | mobile |
| Desktop (iced) | current | existing | native Rust, shared wgpu device | iced |

One bundle serves both shells. The web build picks the shell from the browser's user agent,
so a phone's "desktop site" mode opens the desktop shell and a touch PC opens the desktop shell
too; the web settings also expose an explicit `界面模式` override. Native builds fix the shell
from their compile target and expose no choice. The PC browser build costs nothing extra in
phase 2 and is the fastest place to develop the desktop shell before Tauri is wired. The app
fills the window in both shells, with no desktop-preview device frame, and the desktop shell
supports touch scrolling and two-finger pinch zooming.

Not in scope for v1: text selection/copy on touch, cross-page selection, reflow mode,
annotations, OCR, cloud sync, multi-tab, printing.

## 2. Decisions at a glance

| # | Decision | Choice | Why |
| --- | --- | --- | --- |
| D1 | Shared UI stack | Vite 7 + TypeScript + Svelte 5 | smallest runtime among mainstream frameworks, compiled output, no VDOM churn while scrolling, first-class TS; keeps the bundle next to the wasm engine in size |
| D2 | Packaging shell | Tauri 2 (2.12+) | already decided in `ui-platform-options.md`; one config for desktop + Android + iOS, system WebView, native Rust process |
| D3 | Engine in the browser | `ofdbox-reader-wasm` (wasm-bindgen, cdylib) | the engine already builds for wasm32; only the port is new |
| D4 | Engine in Tauri | native worker thread (`ofdbox-reader-engine`) | real threads, no 4 GB wasm cap, full memory budget, native font/file access; ~3-5x faster tiles than wasm |
| D5 | Tile transport | web: raw RGBA (zero-copy transfer); Tauri: PNG over a custom protocol | PNG encode+decode is cheap for 512 px tiles and keeps the JS bridge out of the hot path; raw bytes would be ~1 MB per tile over IPC |
| D6 | Raster backend | Web/wasm: CPU (`vello_cpu`) only; native Tauri (Android/PC): CPU default, GPU (wgpu) selectable | WebView offscreen GPU + readback is not faster than CPU for wasm pages (`ui-platform-options.md`, Option A); native clients keep the per-scene CPU fallback for unsupported scenes and let the user opt into wgpu. |
| D7 | Layout ownership | Rust owns page geometry and DPI; TS owns scroll/zoom only | avoids per-frame IPC and keeps the layout math in one place |
| D8 | Page rendering in the DOM | DOM scroll container + one canvas per visible tile | browser compositor does inertial scrolling off the main thread; no canvas ever nears an engine size limit, at any zoom |
| D9 | CJK fonts | lazy assets, not bundled into wasm | 8.35 MB of TTF; only needed for DOCX/PPTX/Markdown and OFD pages without embedded fonts |
| D10 | Tile size | 512 px now, 256 px behind a constant | 512 matches the desktop and the engine; revisit after phase 4 measurements |
| D11 | Mobile vs PC | one UI, **two shells** (responsive), not two apps | rendering, tile queue, overlays, stores and the engine port are shared; only chrome, navigation and input differ |
| D12 | iced desktop | keep it as the current PC app; freeze at bugfix once the web PC build passes parity | no double maintenance while the web shell catches up |

Every choice is reversible except D3/D4 (the two ports are the architecture). D1 can be swapped
for another framework later at the cost of the UI layer only.

Confirmed 2026-11-22: **D1 Svelte 5**, ship **web + Android** first, PC web/Tauri after mobile
parity, **iOS deferred** to phase 8; the web build stays **static-hostable** (`ui/dist` only, no
server features) and a PWA / Service Worker is a later add-on that the build must not require.

Implementation status (2026-11-22): `ui/` exists with the mobile shell (home, reader,
browse/search/more/settings sheets) running on a mock Canvas 2D engine, so the page-tile
pipeline, zoom, page turns and sheets can be reviewed before the engine lands. Next: the wasm
port (phase 1), then the native engine crate and the Tauri shell (phase 3).

Phase 3 progress (2026-11-23): the Tauri 2 shell runs on Windows with the native engine.
`crates/ofdbox-reader-engine` moves the display core onto a document thread (`EngineHandle`,
`Send + Sync`, typed requests) because `TileSource` is `!Send`; `src-tauri` exposes
open/close/search/stats/generation commands plus the `ofdbox://` protocol serving
`/tile/{page}/{dpi}/{col}/{row}.png` and `/thumb/{page}.png`. The protocol responses need
`Access-Control-Allow-Origin` - the WebView origin differs from the protocol origin, and without
it every tile fetch is dropped and pages render blank. The window opens at a phone shape
(420x900 logical, 360-480 x 640-1000 clamp) and the shell fills the window; `open_path`
opens through the Tauri dialog, and the three CJK subsets are embedded with `include_bytes!`.
`OFDBOX_SELFTEST_DOC=<path>` exercises open + protocol in-process and
`cargo run -p ofdbox-reader-engine --example selftest -- <file>` does the same without a window.

Phase 1 progress (2026-11-23): `crates/ofdbox-reader-wasm` builds for `wasm32-unknown-unknown`
(`cargo build --release`, 4m10s) and `wasm-bindgen` emits the glue into `ui/src/engine/pkg`
(gitignored). Measured with thin LTO and no `wasm-opt`: **5.03 MB** wasm, **1.70 MB** gzip, 20 KB
JS glue. `ofdbox-reader-view` and `ofdbox-reader-core` also check cleanly for wasm32. The UI
adapter is `ui/src/engine/wasm-port.ts`; `scripts/build-wasm.ps1` reproduces the artifact.

The port is smoke-tested end to end with `scripts/smoke-wasm.mjs` (Node, this machine, not a
phone): a 4-page OFD opens in 15.3 ms and its first 512×512 tile renders in 25.2 ms (1 MiB RGBA,
grid match), an 11-page PDF opens in 10.4 ms with a 19.6 ms first tile, thumbnails and search
return the expected sizes/counts, and instantiation costs ~24 ms. These are V8-on-desktop
numbers: treat them as a floor, not the mobile target.

## 3. Architecture

One UI, two shells, two engine ports, one engine core.

```text
                     ui/  (Vite + TS + Svelte 5)
  ┌──────────────────────────────────────────────────────────────┐
  │ shells/     mobile  top bar · bottom pill · bottom sheets   │
  │             desktop toolbar · icon rail · docked panels ·   │
  │                     status bar · keyboard shortcuts         │
  │ screens/    home (recents) · reader                         │
  │ reader/     scroll container · tile canvases · gestures ·   │
  │             tile queue · overlay layer                      │
  │ sheets/     thumbs · outline · attachments · search         │
  │             more (night, share, export, settings)           │
  │ platform/    ReaderPort  ·  Capabilities                    │
  └───────────────┬──────────────────────────┬──────────────────┘
                  │ wasm build               │ tauri build
                  ▼                          ▼
        engine.worker.ts                invoke + ofdbox:// protocol
        (wasm-bindgen)                       (native thread)
                  │                          │
                  ▼                          ▼
      ofdbox-reader-wasm             src-tauri + ofdbox-reader-engine
                  └──────────┬───────────────┘
                             ▼
                 ofdbox-reader-view  (DisplayState · DocumentLayout ·
                             │         TileKey · Rasterizer · TileSource)
                             ▼
                 ofdbox-reader-core → ofdbox-folio → folio-ofd/pdf/docx/pptx/markdown
```

What is reused as-is: `ReaderSession`/`ReaderDocument` (open, pages, text, search, outline,
attachments, thumbnails), `DocumentLayout` + `PageSlot`, `TileKey`/`tile_range`/`tile_size`,
`dpi_bucket`/`dpi_for_zoom`/`page_device_size`, `CpuRasterizer`, `TileCache`, `TileSource`
(rasterize + PNG + LRU), `tile_uri_at`/`parse_tile_uri`.

What is new: the two ports, a small geometry query, the UI, and the Tauri shell.

### 3.1 Why the display core is not the UI's state machine here

`DisplayState::plan()` produces `FramePlan` for a canvas that the UI paints tile by tile (the
desktop model). A touch UI wants the *browser compositor* to own scrolling and momentum, so the
UI needs document geometry, not a per-frame plan:

- Rust returns the **page geometry** for a zoom/viewport/DPR: per page `x/y/w/h` in CSS px, the
  quantized tile `dpi`, and the tile grid (`cols`, `rows`).
- TS positions page elements with that geometry and asks for tiles by `(page, dpi, col, row)`.
  The only arithmetic on the TS side is `col * tile_px` inside one page.
- Scroll and pinch never cross the engine boundary.

A new, small API in `ofdbox-reader-view` provides this (`geometry_view` / `DocumentGeometry`), built
on the same `DocumentLayout` and DPI helpers the desktop uses, so there is still one layout
implementation. A conformance test asserts it agrees with `DisplayState::plan()` for a table of
view states.

### 3.2 The two ports

`ui/src/platform/reader-port.ts` is the contract; both adapters implement exactly it.

```ts
interface ReaderPort {
  open(input: { name: string; bytes: ArrayBuffer; password?: string }): Promise<DocInfo>;
  geometry(input: { viewportCss: [number, number]; zoom: number; mode: ViewMode; dpr: number })
    : Promise<DocGeometry>;
  tile(key: TileKey): Promise<ImageBitmap>;
  thumbnail(input: { page: number; widthPx: number }): Promise<ImageBitmap>;
  outline(): Promise<OutlineItem[]>;
  attachments(): Promise<AttachmentInfo[]>;
  saveAttachment(id: number, name: string): Promise<boolean>;
  search(query: string): Promise<SearchHit[]>;
  pageText(page: number): Promise<string>;
  setFonts(fonts: { name: string; bytes: ArrayBuffer }[]): Promise<void>;
  close(): Promise<void>;
  stats(): Promise<EngineStats>;
}
```

- **wasm adapter**: `open` copies bytes into wasm memory; `tile` runs inside the engine worker and
  returns a raw RGBA buffer that is transferred (zero copy) to the main thread, which turns it into
  an `ImageBitmap`. Metadata calls are direct wasm calls (sub-millisecond).
- **Tauri adapter**: `open` sends bytes as a raw IPC body (`ArrayBuffer`, no base64);
  `geometry`/`outline`/`search` are `invoke` calls; `tile` is
  `fetch('ofdbox://tile/<page>/<dpi>/<col>/<row>.png?g=<generation>')` → `createImageBitmap(blob)`,
  served by `TileSource::tile_png` inside the custom protocol handler, i.e. no JS bridge in the hot
  path and the WebView's own image decoder/cache does the work. Tauri maps a custom scheme to a real
  URL per platform (`http://ofdbox.localhost/...` on Windows, `ofdbox://localhost/...` elsewhere),
  so the base comes from one config value and never from a hardcoded string (`tile_uri_at` already
  takes a base).

`Capabilities` covers what the two hosts do differently: file picking, recents, export, share,
preferences, safe-area/insets. Web uses the File System Access API with an `<input type=file>`
fallback, IndexedDB for recents and `localStorage` for preferences; Tauri uses the `dialog`, `fs`,
`store`, `opener`, `os` plugins, with SAF on Android.

### 3.3 Engine-side worker protocol (Tauri)

`ofdbox-reader-engine` owns one document thread per window (no UI toolkit types):

```text
UI (WebView)                          document thread
  invoke("open", raw bytes) ─────────▶ open + fonts + page sizes
  invoke("geometry", view)  ─────────▶ DocumentLayout / DPI (cached per view signature)
  ofdbox://tile/...         ─────────▶ TileSource::tile_png(key, generation)
  invoke("search", query)   ─────────▶ search + rects
                                        (queue bounded, stale jobs dropped by generation)
```

The protocol handler blocks on a channel with a timeout; a cancelled generation answers `204`.
Opening a second document bumps the generation, so queued tiles of the previous file are dropped
the same way the desktop does it.

### 3.4 One UI, two shells

The PC build is not a second implementation: it is the same bundle with a different chrome layer.
Shared without a shell:

- design tokens (spacing, radii, colours, type scale) transcribed from `design/ofdbox-reader-ui/`;
- `reader/` (scroll container, tile canvases, tile queue, overlay layer) and every panel component;
- all stores and the whole `ReaderPort` / `Capabilities` surface;
- every screen (home, reader) and every sheet/panel.

Only three things branch on the shell:

| Area | Mobile shell | Desktop shell |
| --- | --- | --- |
| Chrome | top bar (back, title, search, more), floating page pill (`‹ 12 / 48 › − 100% +`), bottom sheets | toolbar (open, recents, page nav, zoom mode, zoom, fit, continuous, search, backend badge, settings, theme, more), left icon rail (thumbnails / outline / attachments / search / history), docked sidebar, status bar |
| Input | pointer + pinch + double-tap, horizontal swipe in single-page mode, long-press menu | wheel (plain = scroll, `Ctrl`+wheel = zoom), keyboard shortcuts, drag & drop a file onto the window, context menu |
| Navigation | one document at a time, sheets are modal | panels persist while reading, sidebar collapsible, multiple documents via recents only |

Everything below the shell is identical, including which pages get rendered and how many tiles are
in flight. That is the point of the exercise: PC and mobile bugs are the same bugs, fixed once.

### 3.5 Desktop parity and the relationship to iced

The web PC build replaces `desktop/` only when it passes a parity checklist:

| # | Parity item | v1 | Note |
| --- | --- | --- | --- |
| 1 | Open (dialog, drag & drop, CLI argument, recents) | required | CLI argument only in the Tauri build |
| 2 | Page navigation, page indicator, Home/End | required | |
| 3 | Zoom modes 1:1 / fit width / fit height / fit page / free zoom | required | |
| 4 | Continuous scrolling and single-page mode | required | |
| 5 | Thumbnails sidebar, outline sidebar | required | |
| 6 | Search with highlights and result list | required | |
| 7 | Password prompt, missing-font prompt | required | |
| 8 | Settings (compaction, memory profile, theme, native render backend, backend info) | required | |
| 9 | Status bar (file, page, zoom, mode, page size, DPI, compaction, parse time) | required | renderer/badge shows `native` or `wasm`, not GPU/CPU |
| 10 | Keyboard shortcuts (`←/→/PgUp/PgDn/Space/Home/End/+/-/0/f/p/c/o/Ctrl+C/Esc`) | required | |
| 11 | Attachments sidebar (list + save/download) | required | |
| 12 | Text selection + copy | P2 | shares the touch-selection work |
| 13 | Zero-copy GPU tiles (iced only) | **not ported** | see below |

What the web PC build gives up: the iced app renders tiles with folio's wgpu backend into textures
shared with iced's own device (no readback, no encode). A WebView can only receive pixels, so the
browser/wasm build stays on the CPU-tile + PNG path. Native Tauri clients (Android and PC) bundle
the native engine instead: they can opt into the wgpu backend in settings, but it still pays
offscreen GPU + readback (no zero-copy) and falls back to CPU for unsupported scenes. If WebGPU in
the WebView ever becomes the dominant PC complaint, that is a separate project, explicitly not
planned here.

What the web PC build buys (the reasons this plan exists; to be confirmed on the first PC build):
one UI for mobile and PC, hot reload during development instead of Rust compile cycles, CSS for
text-heavy chrome, IME and accessibility from the platform WebView, no wgpu driver dependency, and
one packaging pipeline (Tauri) with its updater.

Freeze rule: iced stays the default PC app until the checklist passes. After that, the web/Tauri
build is the default, iced receives bugfixes only, and removing it is a separate decision (it is
still the only zero-copy GPU consumer and the reference implementation of `DisplayState::plan()`).

### 3.6 PDF backend strategy

`ofdbox-folio` is a separate repository that is under active compatibility work: this project
treats it as read-only and does not patch it for the web frontends.

- **Every reader target compiles folio's `hayro-syntax` source and only that source.** It is a
  lazy PDF reader: on a 131 MB, 1658-page document it opens in ~7 ms with ~8.5 MB resident
  instead of lopdf's ~413 MB peak (`ofdbox-folio/docs/hayro-migration.md`), which decides
  whether large PDFs are usable on a phone and on the web at all.
- **Native (Tauri)**: open by path so the source can mmap the file (`Document::open_path`).
  SAF/content URIs cannot be mapped, so copy them into the app cache and pass a real path.
- **Web (wasm32)**: open from bytes. `memmap2` ships a stub for non-unix/windows targets and
  `Document::open_path` is already `cfg(not(target_arch = "wasm32"))`, so `hayro-syntax` builds for
  wasm32 as-is and the wasm port never reaches the mmap path. Verified with
  `cargo check -p ofdbox-folio-pdf --target wasm32-unknown-unknown --features hayro-syntax`.
- **Optional upstream cleanup** (folio maintainers' call, not a reader change): split the mmap
  dependency out of `hayro-syntax` into a native-only `hayro-mmap` feature so the wasm bundle does
  not carry an unused dependency. Nothing in this plan depends on that split.

## 4. UI design and rendering details

The rendering rules below are shell-independent; the mobile/desktop chrome is §3.4.

### 4.1 Tile pipeline: bytes to pixels

A page is never transferred as an image. The whole page stays in the engine; only 512 px tiles
leave it, and the UI draws each tile into its own small canvas inside the page's layout box.

```text
document bytes
   │  ReaderSession::open_bytes
   ▼
folio Document ──► Page/Scene (IR, parsed + compacted, stays in the engine)
   │  ViewCore::tile_view(key)  → TileView { size_px, origin_px, dpi }
   ▼
CpuRasterizer::rasterize_scene(scene, view)        (vello_cpu, region render)
   │  TileImage { width, height, RGBA8 straight alpha }   ≤ 512x512 = 1 MB
   ▼
tile cache (LRU, byte budget)  ──┬── wasm port: Uint8Array view over wasm memory
                                 └── native port: PNG bytes (20-60 KB for text)
   │                                         │
   │ Web Worker ── transfer ──► main thread  │ custom protocol ──► WebView
   ▼                                         ▼
ImageData → createImageBitmap              fetch → Blob → createImageBitmap
   └──────────────────┬──────────────────────┘
                      ▼
          canvas.drawImage(bitmap, col*512, row*512)   // or transferFromImageBitmap
                      ▼
             one <canvas> per mounted tile inside the page box
```

Tile identity and geometry:

- `TileKey { page, dpi, col, row }`, `TILE_PX = 512`; the tile DPI is the zoom/DPR product
  quantized to an integer (`dpi_for_zoom` then `dpi_bucket`), so a tile is valid for any zoom that
  lands in the same bucket.
- Device size: `page_device_size(mm, dpi) = ceil(mm * dpi / 25.4)`. A4 at 144 DPI is 1191×1684
  device px → 3×4 = 12 tiles; edge tiles are smaller (`tile_size`).
- Each tile is rendered as its own region over the scene (`render_scene_region`). Batches are
  cheaper per tile: `tile_png_batch` renders the union rectangle in one traversal and crops
  (bounded by `MAX_UNION_PIXELS`), which also removes any anti-aliasing seam at tile borders.
- The engine caches the RGBA tile (`TileCache`, mobile 32 MB ≈ 32 tiles), so the PNG encode and the
  transport only happen on a cache miss.
- `generation` (bumped on open/layout/font change) travels with every request and answer: a tile
  rendered for the previous document is dropped instead of painted.

The two transports:

| | wasm (browser) | native (Tauri) |
| --- | --- | --- |
| Call | `tile_rgba(page, dpi, col, row, generation)` inside the engine worker | `GET ofdbox://tile/{page}/{dpi}/{col}/{row}.png?g={generation}` |
| Payload | 1 MB RGBA (edge tiles smaller) | PNG, ~20-60 KB for a text page |
| Crossing | copy out of wasm memory into an `ArrayBuffer`, then transfer it (zero copy) to the main thread | handled by the WebView, no JS bridge |
| Decode | `new ImageData(buf, w, h)` then `createImageBitmap` | `createImageBitmap(blob)` (WebView decoder, off the JS thread) |
| Cost | ~0.2 ms copy + ~0.3 ms ImageData + GPU upload | 3-8 ms PNG encode (native, on the document thread) + decode |

```rust
// wasm port (engine.worker.ts calls this; the FFI signature is wasm-bindgen's)
#[wasm_bindgen]
pub fn tile_rgba(page: u32, dpi: u32, col: u32, row: u32, generation: u64) -> Option<Uint8Array>;
```

```ts
// engine.worker.ts — must copy before transferring: a view into wasm memory is not transferable
const view = engine.tile_rgba(page, dpi, col, row, generation)!;
const copy = new Uint8ClampedArray(view.length);
copy.set(view);
postMessage({ key: { page, dpi, col, row }, generation, w, h, buf: copy.buffer }, [copy.buffer]);
```

```ts
// main thread — both ports end in the same call
const bmp = await createImageBitmap(new ImageData(new Uint8ClampedArray(buf), w, h));
// or, native: const bmp = await createImageBitmap(await (await fetch(tileUrl)).blob());
ctx.drawImage(bmp, col * TILE_PX, row * TILE_PX);
```

```rust
// src-tauri/src/protocol.rs — reuses the existing tile URI and PNG path
.register_uri_scheme_protocol("ofdbox", move |_app, request| {
    let Some((key, generation)) = parse_tile_uri(request.uri()) else {
        return bad_request();
    };
    match state.tiles.lock().unwrap().tile_png(key, generation) {
        Ok(Some(png)) => response_png(png),       // 200 image/png
        Ok(None) => response_empty(),             // 204: stale generation or key out of range
        Err(error) => response_error(error),
    }
})
```

Why the two payloads differ: the wasm path already owns the bytes, so any encoding would be pure
overhead; the native path has to cross the WebView boundary, where a 1 MB memcpy per tile through
the IPC bridge is worse than a 20-60 KB PNG encoded off the UI thread and decoded by the platform.
The raw-RGBA `invoke` variant (`tauri::ipc::Response`) stays as a fallback flag in case a device
shows PNG encoding as the bottleneck.

### 4.2 Display: DOM scroll container, one canvas per tile

- **Why not one canvas per page**: canvas backing stores are capped per engine and the canvas
  silently becomes unusable past the cap (iOS: 16,777,216 px area / 4096 per side; Chromium:
  268,435,456 px area / 65,535 per side; small-memory iOS devices: 3-5 Mpx). Page device pixels are
  `mm/25.4 * 96 * zoom * dpr`, so A4 at 400% on DPR 2 is 6350×8980 = 57 Mpx (228 MB) - over every
  limit, at exactly the zoom where a user zooms in to read small print. Clamping the DPI and scaling
  the canvas up with CSS (the PDF.js approach) keeps the canvas alive but makes that zoom blurry,
  which throws away the one thing the tile engine is good at.
- **What is bounded instead**: the page box is pure layout (paper colour plus shadow); each tile is
  its own small `<canvas>` of at most 512×512 device px, mounted only while it is visible. Zoom then
  changes the *number* of tiles, never the size of one, so no canvas can ever approach an engine
  limit.
  ```html
  <div class="scroller">                              <!-- absolute inset:0, overflow:auto -->
    <div class="content" style="width:…;height:…">    <!-- total document size from geometry -->
      <div class="page" style="left:…;top:…;width:388px;height:549px">
        <canvas class="tile" width="512" height="144"
                style="position:absolute;left:0;top:256px;width:256px;height:72px"></canvas>
        <!-- only the mounted tiles: visible plus one row/column of margin -->
        <div class="overlay">…search rects, bookmarks…</div>
      </div>
    </div>
  </div>
  ```
- **Mount / recycle**: a pool of canvases keyed by `TileKey`. The rAF pass mounts the visible set
  plus a margin, and unmounts the rest (dropping the element and calling `bitmap.close()`); a phone
  keeps roughly 20-40 mounted tiles, a desktop up to ~64, independent of document size and zoom.
- **Drawing**: `canvas.getContext('bitmaprenderer').transferFromImageBitmap(bitmap)` hands the bitmap
  to the canvas without a copy and without 2D drawing overhead; `drawImage` on a 2D context is the
  fallback where `bitmaprenderer` is unavailable. A tile canvas is written once per tile and never
  repainted.
- **Seams**: tile CSS size is `TILE_PX / dpr`, which is only integral at integer DPR. Boundaries are
  therefore computed cumulatively in CSS px - `x(col) = round(col * TILE_PX / dpr)`, `left = x(col)`,
  `width = x(col + 1) - x(col)` - so neighbours share an integer edge: no gaps, no overlap, no
  sub-pixel resampling.
- **Placeholder and progressive fill**: the page div paints the paper colour and a subtle shadow, so
  an empty page reads as a blank sheet and missing tiles are just paper. No base64 `data:` URL, no
  full-page image, no flash of black.
- **Scroll**: the scroll handler only records `scrollTop` and schedules the rAF pass; the browser
  compositor owns scrolling and momentum, so no engine call and no painting happens per frame.
- **Zoom**: pinch / `Ctrl`+wheel applies a CSS `transform: scale()` to `.content` while the gesture
  runs (instant feedback, zero tile work); on gesture end `geometry()` returns the new DPI bucket.
  Old tile canvases stay painted (CSS-scaled) until their replacements arrive and are then swapped
  one tile at a time, so the page never turns blank and the sharpening is incremental.
- **Extreme zoom**: at 800% an A4 page box is about 12,700×17,960 CSS px - a scroll extent, not
  memory - and the mounted canvas set stays at 20-40 tiles of 512². Page size and zoom do not
  interact with canvas limits at all; the only cost of zooming in is more tiles to fetch.
- **Optional whole-page blit** (not in v1, only if measurements ask for it): when the page's device
  area is ≤ 4 Mpx (phone fit-width, desktop 100% and below), request one whole-page bitmap
  (`render_page`) and draw it into a single page canvas. Same pixels, fewer DOM writes; the tile path
  stays the reference.
- **Overlays** are DOM siblings of the tile canvases: page millimetres → CSS px as
  `page.x + (mm_x / page_mm_w) * page.w`, so highlights follow zoom/scroll for free and never force
  a tile repaint.
- **Memory accounting**: the JS side keeps its own budget for mounted tile canvases and bitmaps
  (each 512² tile is ~1 MB of backing memory) and closes bitmaps on unmount; the engine's
  `TileCache` is a separate budget. Both are capped by the profile in §6.

Further details, still shared by both shells:- **Design references**: `design/ofdbox-reader-mobile/01-reading.png` (mobile),
  `design/ofdbox-reader-ui/01-main-light.png` (PC).
- **DPR**: use `min(devicePixelRatio, 2)` for rendering; the tile DPI already quantizes, so a DPR
  change only invalidates tiles, never layout.
- **Gestures**: pointer events only (mouse, pen, touch in one path). Pinch = two-pointer distance
  ratio applied as a CSS transform on `.content` while the gesture runs, then a
  `geometry()` call at gesture end. Double-tap toggles fit-width ↔ 2x. Single-page mode swipes
  horizontally (`‹ 12 / 48 ›` pill from the design); continuous mode is a setting. On desktop the
  same code path handles `Ctrl`+wheel zoom, plain wheel scroll and keyboard shortcuts.
- **Default mode per shell**: mobile opens in single-page fit-width (the design's model); desktop
  opens in continuous fit-width, matching the iced app's current behaviour.
- **Sidebar thumbnails (desktop)**: the same thumbnail port, but a docked 2-column list of 48+ pages
  is virtualized (only visible rows are requested), exactly like the mobile sheet's row window.
- **Window chrome (desktop)**: native decorations for v1 (title bar, min/max/close from the OS);
  the custom title bar drawn in the design is a later polish item because it needs per-platform
  window control handling.
- **Chrome**: top bar and bottom pill are `position: fixed` with `env(safe-area-inset-*)` padding;
  sheets are `<dialog>`-like bottom sheets with spring-ish CSS transitions, matching
  `02-thumbnails-sheet.png` and `05-more-sheet.png`.
- **Theming**: CSS custom properties for light/dark; the night mode in the more-sheet flips a
  `data-theme` attribute. The tile canvases stay white-on-white; only chrome and page background
  change (inverting rendered content is out of scope).
- **i18n**: UI strings live in `ui/src/lib/locales/` (Simplified and Traditional Chinese,
  English, Japanese, Korean, Spanish, French, German, and Brazilian Portuguese) behind a
  reactive `strings` facade. The settings sheets expose a persisted language preference; the
  default resolves the browser/WebView locale, and adding another locale means extending the
  dictionary map and `LANGUAGE_OPTIONS`.
- **State**: Svelte 5 runes, one `reader` store (document, geometry, page, zoom, mode, overlays)
  plus one `recents` store; no external state library.

### 4.3 Why a canvas per tile rather than one `<img>` per tile

An `<img>` per tile is a legitimate design - the removed Dioxus webview build did exactly that
(`TileSource::tile_png` served `ofdbox://tile/...png` into `<img>`, and `present::webview_tiles`
still produces those entries). It has one appeal the canvas does not: the browser owns decode,
threading and caching, and the tile transport is just a URL. The reasons the plan keeps canvas:

| | `<img src=…>` per tile | canvas per tile (`bitmaprenderer`) |
| --- | --- | --- |
| Web (wasm) source | only if the tile is **encoded** first: PNG in wasm costs ~10-25 ms per tile and would eat the whole per-frame budget | raw RGBA goes straight in; no encode step (this is the main reason) |
| Native (Tauri) source | ideal: PNG URL, no JS at all | PNG → `createImageBitmap` → one extra decode+upload per tile |
| Decode | browser image pipeline, off-thread | `createImageBitmap` off-thread, or `transferFromImageBitmap` (zero copy) |
| Memory control | decoded pixels live in the browser's image cache; eviction is opaque, `bitmap.close()` has no equivalent | explicit: we know every tile is ~1 MB, close it on unmount, keep the budget in §6 |
| Scheduling | load starts as soon as the element has `src`; cancel = remove/reassign; no priority | we own the queue: priority, dedupe, cancellation, per-frame budget |
| Readiness | paint timing tied to the browser's decode | we swap the bitmap in only when it is ready |
| Two hosts | needs an encode path on web, so the two ports diverge | one presenter for both |

Decision: canvas per tile as the single presenter; the `<img>` route stays available as a
native-only fallback behind one switch (the protocol and `webview_tiles` already support it), and
thumbnails / whole-page previews may use `<img>` freely since they are few, small and infrequent.

## 5. Fonts

The three CJK fonts that the removed web build shipped were deleted with it in `2a11fe7`; they are
Google Noto GB2312 subsets under SIL OFL 1.1 and have been restored into `ui/public/fonts/` from
that commit (`git restore --source=2a11fe7^ -- web/public/fonts`).

| File | Size |
| --- | ---: |
| `ofdbox-hei-gb2312.ttf` | 2.11 MB |
| `ofdbox-kai-gb2312.ttf` | 3.32 MB |
| `ofdbox-song-gb2312.ttf` | 2.92 MB |

- Web: served as static assets, fetched on demand (never inside the wasm bundle), cached by the
  HTTP cache (an optional Service Worker can precache them later). `ui/src/lib/fonts.ts` loads them
  once per page when the opened file is DOCX, PPTX or Markdown and registers them through
  `ReaderPort::setFonts`; the wasm `Engine` applies them on the next `open` (bundle-free: 5.04 MB
  wasm stays 5.04 MB with fonts present).
- Android: shipped in `assets/fonts` of the Tauri project, read from disk on demand
  (`ReaderSession::set_local_fonts_shared`); native hosts prefer folio's `default_font_dirs()`
  system faces before falling back to the bundled subsets.
- Fonts are only needed for DOCX/PPTX/Markdown layout and for OFD/PDF pages whose fonts are neither
  embedded nor available; `has_missing_fonts` drives a single prompt instead of silent fallback.
- Follow-up (not v1): subset per document, or map to Android system CJK fonts
  (`/system/fonts/NotoSansCJK*`) before shipping the assets inside the APK.

## 6. Memory budget

Mobile defaults (the desktop's `page 64 / image 256 / tile 48` MB is too generous on a 4 GB phone):

| Host | page cache | image budget | tile cache | DPR | JS tile canvases |
| --- | ---: | ---: | ---: | --- | --- |
| Mobile (Android app or mobile browser) | 32 MB | 96 MB | 32 MB | ≤ 2 | 24 MB (~24 tiles) |
| Desktop (Tauri app or desktop browser) | 64 MB | 256 MB | 48 MB | ≤ 2 | 64 MB (~64 tiles) |
| Desktop (iced, unchanged) | 64 MB | 256 MB | 48 MB | native | n/a |

Values flow through the existing `ReaderCacheOptions`; the UI keeps a settings sheet
(memory profile: low / balanced / fast) that writes a preference and reopens the document.

## 7. Repository layout and builds

```text
ofdbox-reader/
  ui/                          # shared frontend (npm package, not part of the Cargo workspace)
    src/screens/               # home, reader
    src/components/            # top bar, page pill, sheet, thumb
    src/panels/                # browse (thumbs/outline/attachments/bookmarks), search, more, settings
    src/lib/                   # geometry, port, mock-port, state, strings, icons
    src/app.css                # design tokens (see docs/mobile-design-spec.md)
    index.html, vite.config.ts
  crates/ofdbox-reader-wasm/   # cdylib, wasm-bindgen: ReaderPort over ViewCore
  crates/ofdbox-reader-engine/ # native: document thread, tile PNG service, DTOs (serde)
  src-tauri/                   # Tauri 2 app (desktop + Android); depends on ofdbox-reader-engine
    src/{lib,commands,protocol,session}.rs
    tauri.conf.json
    gen/android, gen/apple
  desktop/                     # unchanged (iced, current PC app)
```

Cargo workspace: add `src-tauri` to `members`, keep `default-members` unchanged so
`cargo test` stays as fast as today; `ofdbox-reader-wasm` is only ever built with
`--target wasm32-unknown-unknown`.

```powershell
# wasm engine (web)
cargo build -p ofdbox-reader-wasm --release --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir ui/src/engine/pkg `
  target/wasm32-unknown-unknown/release/ofdbox_reader_wasm.wasm
wasm-opt -Oz --enable-simd ui/src/engine/pkg/ofdbox_reader_wasm_bg.wasm -o ui/src/engine/pkg/ofdbox_reader_wasm_bg.wasm

# web dev / build
pnpm -C ui install
pnpm -C ui dev                 # browser, wasm engine
pnpm -C ui build               # ui/dist for any static host

# Tauri (desktop, then Android)
pnpm tauri dev
pnpm tauri android dev         # needs ANDROID_HOME + NDK_HOME + JDK 17
pnpm tauri build
```

Scripts live in `ui/package.json`; a `scripts/build-wasm.ps1` wraps the three cargo/bindgen/opt
steps so nobody memorizes the flags. `wasm-bindgen-cli` version must match the `wasm-bindgen`
crate version in `Cargo.lock`.

## 8. Prerequisites (not yet installed on this machine)

Checked 2026-11-22: `rustup target list --installed` has `wasm32-unknown-unknown` only; there is no
`node`/`pnpm`, no JDK, no Android SDK/NDK, no `wasm-bindgen`/`tauri` CLI.

| Need | Version | For |
| --- | --- | --- |
| Node.js | 22 LTS (Vite 7 needs ≥ 20.19 / 22.12) | ui build, Tauri CLI JS side |
| pnpm | 10 | workspace package manager |
| JDK | 17 | Gradle, Android |
| Android SDK | platform 35, build-tools 35 | Android |
| Android NDK | r27 | Rust linker for Android |
| `tauri-cli` | 2.12+ | `tauri dev/build`, `android init` |
| `wasm-bindgen-cli` | matches `Cargo.lock` | wasm glue |
| `binaryen` (`wasm-opt`) | latest | wasm size |
| rustup targets | `aarch64-linux-android`, `armv7-linux-androideabi`, `i686-linux-android`, `wasm32-unknown-unknown` | mobile + web |
| macOS + Xcode 15 | only for iOS | phase 8 |

No C/C++ dependency is needed on the engine side: the render path is pure Rust
(`vello_cpu`, `skrifa`, `ttf-parser`, `png`, `jpeg-decoder`, `tiff`, `justbig2`), so Android/iOS
cross-compilation does not pull in NDK C builds.

On this Windows box the DSH file sandbox confines executables that live *inside* the workspace, so
Node/npm installed under the workspace cannot write `node_modules` there; install Node outside it
(used here: `%LOCALAPPDATA%\Programs\node-v22`).

## 9. Performance budget and measurement gates

Baselines from the existing docs: CPU tile 4-8 ms warm on desktop, 13-15 ms per tile in wasm
(SIMD128), whole-page CPU render 159 ms for 12 tiles.

| Metric | Gate | Where |
| --- | --- | --- |
| Mobile: first page visible after open | ≤ 400 ms (native app), ≤ 1.2 s (mobile web, cold wasm) | phase 4 |
| Mobile: tile latency warm | ≤ 10 ms native mid phone, ≤ 25 ms wasm | phase 4 |
| Mobile: pinch end → sharp tiles | ≤ 300 ms for the visible viewport | phase 4 |
| Extreme zoom and oversized pages | A4 at 800% and A0/报纸 at 200%: 60 fps scroll, mounted tile canvases ≤ 48, every canvas ≤ 512² | phases 3 / 4 |
| Mobile: cold start (Android) | ≤ 2.5 s to home screen | phase 4 |
| Scroll (both shells) | 60 fps compositor scroll; no main-thread work > 8 ms per frame | phases 3 / 6 |
| Web bundle | wasm ≤ 5 MB raw / ≤ 2 MB brotli; fonts never in the initial load | phase 2 |
| APK (arm64 split) | ≤ 25 MB | phase 4 |
| Memory, 48-page OFD at fit-width | mobile ≤ 250 MB RSS; desktop ≤ 600 MB RSS | phases 4 / 6 |
| PC: first page visible after open | ≤ 600 ms (native app), ≤ 1.5 s (browser, cold wasm) | phase 6 |
| PC: tile latency warm | ≤ 6 ms native, ≤ 15 ms wasm (laptop) | phase 6 |
| PC: parity checklist (§3.5) | all `required` rows pass | phase 6 |

Measurement harness: a `ui/bench/` page that opens a sample from `样例库/` and reports timings
through `stats()`, plus Chrome DevTools tracing on the Android device (`chrome://inspect`).

Measured so far (2026-11-23, thin LTO, no `wasm-opt`): the browser engine is 5.03 MB of wasm
(1.70 MB gzip) plus 20 KB of glue, i.e. inside the bundle gate above; the final build adds fat LTO
and `wasm-opt -Oz`, which should land closer to 4 MB / 1.5 MB.

## 10. Risks

| Risk | Impact | Mitigation |
| --- | --- | --- |
| Android WebView canvas behaviour differs from Chrome (bitmaprenderer, gesture events) | rendering glitches, dropped frames | canvases are 512² tiles, `drawImage` fallback when `bitmaprenderer` is missing, test on API 24 and API 35 devices early (phase 4 gate) |
| Extreme zoom or an oversized page (A0, long newspaper pages) | canvas limits, huge scroll extents | one canvas per tile caps every canvas at 512²; zoom only changes the tile count; gate in §9 covers A4 at 800% and A0 at 200% |
| wasm bundle (≈4.5 MB) + 8 MB fonts on mobile web | slow first load on 4G | brotli static hosting, Service Worker precache, fonts lazy, loading screen with progress; web can drop DOCX/PPTX/Markdown features if needed (format parity is a UI decision) |
| wasm memory never shrinks (old 512-based observations) | OOM on very large documents in the browser | smaller budgets in web, `close()` frees the whole worker (terminate + recreate), refuse > 100 MB files with a clear message |
| Native tile transport slower than expected on Android (PNG encode per tile) | watermarked scroll | measure gate in phase 4; fallback A: raw RGBA over `ipc::Response`; fallback B: engine in wasm inside Tauri (same UI, one flag) |
| Tauri 2 mobile maturity (SAF, share, lifecycle, back button) | platform bugs | keep platform glue in one `src-tauri/platform` module; the web build keeps working as the reference |
| Two ports drift | inconsistent behaviour between web and app | one TS contract, one Rust core, shared conformance fixtures (`ui/test/conformance`) run against both ports on CI |
| Two PC applications to maintain during the overlap | double fixes, divergent behaviour | iced is frozen at bugfixes once §3.5 passes; mobile track does not touch iced at all |
| Tauri on Linux uses WebKitGTK, a different engine from WebView2/WKWebView | PC layout or canvas bugs on Linux only | PC gate runs on Windows first; Linux is best-effort, the browser build is the reference for engine bugs |
| A WebView cannot reach iced's zero-copy GPU path | PC is slower than iced on very large pages at high zoom | accepted trade-off (§3.5); CPU+PNG path is the same as mobile, and the CPU backend is already the desktop fallback |
| Desktop browser wasm memory on big documents | PC web build hits the 32-bit wasm limit before the Tauri build does | PC defaults stay at mobile-safe budgets for the web build, native build gets the desktop budgets |
| iOS needs macOS | cannot build on this machine | phase 8, or a CI macOS runner; the UI and engine are known to build for aarch64-apple-ios |
| Gesture/scroll jank from Svelte reactivity on scroll | dropped frames | scroll listener only updates a `scrollY` rune; tile loading runs through a rAF queue with a per-frame budget (the old web build's 12 ms stepping loop is the model) |

## 11. Phases

Two tracks. The mobile track (P0) runs to completion first; the desktop track (P2) reuses the same
engine and UI and only adds a shell plus the parity pass. Rough effort in developer-days; each phase
ends with a runnable artifact.

| Phase | Track | Content | Exit criterion | ~days |
| --- | --- | --- | --- | ---: |
| 0 | both | toolchain install (Node/pnpm/JDK/SDK/NDK/CLIs), rustup targets, `tauri android init` | `cargo build -p ofdbox-reader-wasm --target wasm32` and `pnpm tauri android dev` both run | 1 |
| 1 | both | engine: `geometry_view` in `reader-view`; wasm port; native engine crate; tile PNG protocol; DTOs | same document renders identical tiles from both ports (fixture test), geometry conformance test green | 4 |
| 2 | mobile | UI core + mobile shell: home/recents, reader (scroll, canvases, tile queue, page nav, pinch/double-tap), light/dark, safe areas | opens OFD/PDF/DOCX/PPTX/MD in a phone-sized browser; 60 fps scroll on a laptop viewport; bundle gate met | 8 |
| 3 | both | Tauri shell on Windows: native port, custom protocol, dialogs, recents via `store`, CLI argument | feature parity with the browser build on Windows | 2 |
| 4 | mobile | Android: SAF open, back button, share/export, fonts from assets, lifecycle (pause/resume), memory profile, APK splits | gates in §9 met on a mid-range phone | 8 |
| 5 | mobile | panels: thumbnails, outline, bookmarks, search + highlights, more-sheet, settings, password prompt, missing fonts | design screens 01/02/03/04/05 implemented | 6 |
| 6 | desktop | desktop shell: toolbar, icon rail, docked sidebar, status bar, keyboard, `Ctrl`+wheel, drag & drop; then the §3.5 parity pass against iced | every `required` parity row passes; iced freezes | 8 |
| 7 | both | release: static-hostable web bundle (brotli, cache headers), Tauri desktop packaging, APK signing docs | `ui/dist` deploys to any static host; installable PC and Android artifacts | 1 |
| 8 | deferred | iOS build (needs macOS + Xcode) and PWA / Service Worker | TestFlight build; offline reload | 4 |

Total ≈ 30 developer-days to the mobile release (phases 0-5, 7), ≈ 9 more to PC parity (phase 6).
Phases 1-2 are the critical path and can start in parallel with the toolchain install. Phase 8
starts only when a Mac is available or the PWA is wanted.

## 12. Open questions

Answered 2026-11-22: UI framework (Svelte 5), one UI with two shells for mobile and PC, platform
order (mobile web + Android first, PC after, iOS deferred), web delivery (static-hostable, PWA
later). Remaining:

1. **Text selection + copy**: confirm it is P2 for both shells. It is the only feature that pulls
   selection/hit-test plumbing into the UI, and it is the one item PC parity lists as optional while
   iced still has it.
2. **Package identifiers**: `com.ofdbox.reader` for Android, plus the Tauri desktop product name and
   whether the PC app installs side by side with iced during the overlap (different app id).
3. **Document library**: v1 shows only the current document plus recents; a library/folder screen is
   out of scope unless requested.
4. **Sample devices**: Android API 24 low-end and API 35 mid-range for phase 4; which PC (Windows
   version, DPI scale) the phase-6 gates are measured on. Linux support level (best-effort vs
   supported) is still open.
5. **iced end state**: after parity, is iced kept as a zero-copy GPU fallback, or removed once the
   web PC build has shipped for a release cycle?
