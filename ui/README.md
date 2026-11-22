# ui

The shared web frontend for OFDBox Reader (mobile shell first, desktop shell later).
Vite 7 + TypeScript + Svelte 5, no UI kit: the visual language is the token set in
`src/app.css`, transcribed from the OpenPencil mobile page
(`docs/mobile-design-spec.md`).

## Run

```powershell
cd ofdbox-reader/ui
npm install
npm run dev        # http://localhost:1420
npm run build      # ui/dist
npm run check      # svelte-check + tsc
```

### Tauri shell (desktop, Android later)

The shell lives in `src-tauri/` and serves the same `ui/dist` bundle. It opens documents by path
and serves pixels over the `ofdbox://` protocol, so no document bytes cross the JS bridge.

```powershell
# from ofdbox-reader/
npm --prefix ui run build
cargo run -p ofdbox-reader-app          # dev build; loads ../ui/dist
cargo build -p ofdbox-reader-app --release
```

Inside the shell the UI picks the **native** engine automatically (`window.__TAURI_INTERNALS__`);
`?engine=wasm` switches to the wasm engine for comparison and `?engine=mock` to the Canvas 2D
mock. The shell bundles the CJK subsets (`include_bytes!`), so DOCX/Markdown need no download.

`?engine=wasm` boots the real engine instead of the mock (build it first with
`pwsh scripts/build-wasm.ps1`, which needs the wasm32 target and `wasm-bindgen`):

```powershell
npm run build
npm run preview -- --port 4173
# http://127.0.0.1:4173/?engine=wasm
```

Without the query parameter the app runs on the **mock engine**: pages are drawn by Canvas 2D,
so the reader UI (tile mounting, zoom, page turns, sheets) can be reviewed before the wasm
artifact exists.

## Layout

```text
src/
  main.ts               mount point
  App.svelte            shell + screen switch + toast
  app.css               design tokens, phone surface, dark theme
  screens/
    HomeScreen.svelte   recents, open button, settings sheet
    ReaderScreen.svelte scroll container, tile canvases, zoom, sheets
  components/
    TopBar.svelte       back · title · search · more
    PagePill.svelte     ‹ 12 / 48 ›  − 100% +
    Sheet.svelte        scrim + bottom sheet (or full height)
    Thumb.svelte        one page thumbnail
  panels/
    BrowsePanel.svelte  thumbnails / outline / bookmarks tabs
    SearchPanel.svelte  query, hits, jump
    MorePanel.svelte    page progress + 8 actions
    SettingsPanel.svelte theme, memory profile, about
  lib/
    geometry.ts         TS mirror of reader-view geometry + tile math
    port.ts             ReaderPort contract (wasm and native implement it)
    mock-port.ts        Canvas 2D engine used until the wasm port lands
    state.svelte.ts     app/reader state, recents, bookmarks, theme
    strings.ts          Chinese UI strings
    Icon.svelte         inline icon subset
```

## Pixel path

A page is never transferred as an image. The engine renders 512 px device tiles; the UI
mounts **one canvas per visible tile** inside the page box and draws the bitmap with
`drawImage`.

- `ReaderScreen` derives the page device size (`pageDeviceSize`), the tile grid
  (`tileGrid`) and the CSS rect of every visible tile (integer boundaries from
  `tileBoundary`, so neighbours share an edge and never leave seams).
- Mounted tiles are the visible set plus one tile of margin; the canvas set is bounded
  (24 MB of bitmaps on mobile) and independent of zoom, because zoom only changes the
  DPI bucket and therefore the number of tiles, never the size of one canvas.
- Canvas sizes therefore never approach an engine limit (iOS 16.7 Mpx / 4096 px side,
  Chromium 268 Mpx / 65 535 px side). See `docs/mobile-web-stack.md` §4.2.

## Switching to the real engine

`App.svelte` owns one line:

```ts
const port: ReaderPort = new MockPort();
```

The wasm port lives in `src/engine/wasm-port.ts` and implements the same interface on top of the
generated glue. Build the engine once:

```powershell
# from ofdbox-reader/
pwsh scripts/build-wasm.ps1        # wasm-bindgen glue into ui/src/engine/pkg (gitignored)
```

Then swap the line for `await createWasmPort()` in an async bootstrapped `App.svelte` (or keep the
mock as the default and gate the wasm engine behind `?engine=wasm` while the tile pipeline is being
measured).

## Known gaps (tracked in the plan)

- Pinch-to-zoom and momentum tuning on device (v1: double tap, ± buttons, fit width).
- The mock engine synthesizes a 48-page A4 document; it does not parse the picked file.
- Memory profile in settings is UI-only until the engine exposes `ReaderCacheOptions`.
- Share / export need the Tauri shell.
