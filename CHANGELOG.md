# Changelog

All notable changes to OFDBox Reader are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Fixed

- **Tauri startup**: the desktop shell no longer registers the browser build's offline
  service worker. Old Tauri service worker caches are removed and the page reloads once
  when needed, so an upgraded desktop app cannot stay on a stale app shell at the boot
  overlay. Boot failures now retry once and then show a localized error with a reload
  button instead of waiting on the loading screen; the native port also times out its
  first IPC call so startup cannot hang indefinitely.

## [0.4.0] - 2026-12-28

### Added

- **Presentation mode**: every page-based document can run as a full-window, single-page
  slideshow from the current page. Desktop Tauri and web use a toolbar split button (default:
  current page; menu: from the start); native desktop also accepts `F5` / `Shift+F5`.
  Navigation supports arrow keys, PageUp/PageDown, Space, Home/End, mouse clicks, the wheel and
  the HUD controls, with `Esc` to exit. Mobile adds a top-bar play action, a "present from
  start" row in the More sheet, tap zones, swipe navigation, a toggleable HUD and system-back
  exit. Android presentation hides system bars while keeping the screen on through a native
  bridge; web uses Fullscreen, History and Screen Wake Lock APIs with in-page fallbacks. The
  iced desktop app has its own presentation view with the same navigation, HUD timeout, cursor
  hiding and fullscreen handling. Exiting returns to the last presented page and restores the
  previous reader view; adjacent pages are prefetched for faster stepping.

### Changed

- **Dependencies**: `ofdbox-folio` updated from 0.5.0 to 0.6.0. The reader picks up the 0.6.0
  PDF signature-validation fix, PDF form/color/image writer improvements, DOCX/PPTX round-trip
  and mutation-test coverage, and the new `PageLoader` convenience APIs; the workspace feature
  selection is unchanged.

## [0.3.1] - 2026-12-27

### Fixed

- **Windows iced build**: release builds now use the Windows GUI subsystem, so launching the iced
  desktop executable no longer opens a console/Windows Terminal window. Debug builds keep the
  console for diagnostics.
- **Linux release compatibility**: Ubuntu CI and release builds are pinned to `ubuntu-24.04`
  (glibc 2.39) instead of `ubuntu-latest`, so the Linux iced and Tauri artifacts run on Ubuntu
  24.04 and WSL Ubuntu 24.04 rather than requiring a newer glibc.

## [0.3.0] - 2026-12-26

### Added

- **Localization**: the reader UI is available in Simplified Chinese, Traditional Chinese,
  English, Japanese, Korean, Spanish, French, German, and Brazilian Portuguese. The language
  follows the browser or WebView locale by default (Traditional Chinese for `zh-Hant` and
  TW/HK/MO, Simplified Chinese for other `zh*` tags, Brazilian Portuguese for `pt*` tags, and
  English for unsupported locales) and can be overridden in settings. The preference is
  persisted locally, and interface labels update immediately without a reload. Dictionaries
  live under `ui/src/lib/locales/`.
- **Native render backend switching**: the Android settings sheet now offers the CPU/GPU render
  backend choice already available in the desktop render-settings dialog. Native Tauri clients
  persist the selection, restore it before opening the first document, and report a CPU fallback
  when GPU initialization fails instead of leaving the GPU label selected. Unsupported scenes
  still fall back to CPU per page; the wasm/web build stays CPU-only.

### Changed

- **GPU tile rendering**: native GPU tiles now use reusable `ofdbox-folio` capture targets
  and readback buffers pooled by target size and DPI, encoding each tile render and its
  readback in one GPU submission. The capture pool is bounded at 8 MiB and is cleared when
  the rasterizer resets for a new document; unsupported paints still use the CPU fallback.
- **Dependencies**: `ofdbox-folio` updated to the published 0.5.0 release. This brings the
  reusable GPU capture/readback API, full-scene GPU compositing fixes for strokes, curves,
  tiling, clip antialiasing, shadows and cache keys, and bounded GPU resource pools.

### Fixed

- **Zoom tile scheduling**: zooming no longer mounts every intermediate tile window.
  Requests wait for the anchor scroll and for stepped zooms to settle, the viewport
  window uses one bounded tile margin instead of a second full-tile border, and image
  layers release older layers once the active visible images load instead of waiting
  for the eight-second watchdog. This substantially reduces tile requests and stale
  work during high-zoom and rapid zoom gestures.

## [0.2.1] - 2026-12-23

### Changed

- **Dependencies**: `ofdbox-folio` moved from the temporary upstream git `main` dependency to
  the published 0.4.1 release on crates.io. The update brings the published PPTX adapter,
  Microsoft metafile support, JPEG 2000 image handling, and CPU/GPU gradient and text-stroke
  rendering improvements from folio 0.3.0 through 0.4.1.

## [0.2.0] - 2026-12-22

### Added

- **PPTX**: PowerPoint presentations can be opened in the desktop, Tauri, Android and web
  readers and converted to OFD, PDF or PNG through the CLI. Slides are composed and typeset
  through `ofdbox-folio`'s PPTX adapter, which requires the new `pptx` feature; fonts are
  loaded before the eager layout, and the UI file pickers, Android "Open with" filters and
  format labels include `.pptx`. On desktop, presentations open as a single fitted page by
  default.
- **Mobile reader UI**: phones get an immersive reader with a left drawer for thumbnails,
  outline and bookmarks, a grouped More sheet, a document information panel, a bottom pill
  with a drawer button and a transient page counter while the chrome is hidden. The drawer
  closes from the scrim, a drag, the system back gesture or page selection and restores the
  last tab and current page.

### Changed

- **Shell selection**: the desktop browser phone-preview frame is gone and the app fills the
  window. The web build chooses its shell from the browser user agent: a phone's "desktop
  site" mode opens the desktop shell, while a mouse attached to a phone still leaves the mobile
  shell, and a touch PC gets the desktop shell. A web-only `界面模式` setting (`自动` /
  `电脑版` / `手机版`) provides an explicit override. Native builds fix the shell at compile
  time and expose no choice. The desktop shell continues to support touch scrolling and
  two-finger pinch zooming for touchscreen PCs.
- **App icons**: the Tauri desktop icons and Web/PWA icons now use the Vivid Azure bookshelf
  artwork; Android already uses the matching adaptive icon set. Web/PWA adds a separate
  maskable 512 icon plus favicon assets.
- **Dependencies**: `ofdbox-folio` is temporarily taken from the upstream git `main` branch
  because the PPTX support is not part of a published release yet. It will return to a
  crates.io version once folio publishes one.
- **Android test builds**: local debug builds use the Android debug key and always carry the
  test identity (`com.ofdbox.reader.test`, `OFDBox Reader Test`), including Gradle `debug`
  builds; `-TestBuild` applies that identity to a development-signed release build.

### Fixed

- **Web cache invalidation**: the service worker cache name is now hashed from the entire
  build output, so static-only releases such as icon or manifest updates replace the cached
  worker and old cached assets instead of serving stale files to returning visitors.
- **About version**: the settings About section now reads the version from `ui/package.json`
  instead of displaying a hard-coded `0.1.0`.
- **Reader defaults**: every document open now resets the view mode explicitly. Non-PPTX
  documents and every mobile document open in continuous fit-width mode; desktop PPTX
  decks still open as one fitted slide per page.
- **Shell switches**: the reader now follows the current stage element with its resize
  observer, ignores transient zero measurements, and restores the current page after the
  switch, so changing shells no longer leaves the page area unmounted or stuck on a stale
  viewport.

## [0.1.2] - 2026-12-18

### Added

- **PDF**: updated the `ofdbox-folio` dependency to 0.2.0, bringing soft masks, knockout
  transparency groups, non-normal blend modes, device-pixel-aligned tiling patterns and
  gradient patterns, vertical Type0 text layout, AcroForm value fallback/filling,
  improved Type3 fonts, shadings, colour spaces, annotations and signature validation to
  the shared reader engine.
- **Repository governance**: added `CODEOWNERS` for the project maintainers.

### Changed

- **CI**: PR checks now wait for the pull request to be marked ready for review.
- **Web/Android**: bundled asset and version metadata move to 0.1.2 alongside the
  workspace release; the `ofdbox-folio` dependency version is managed independently.

### Fixed

- Corrected the CODEOWNERS team slug so review routing matches the maintainers team.
- Updated the text selection test probe to stay inside the second glyph now that
  `ofdbox-folio` 0.2.0 honors the CIDFont `/DW 1000` advance.

## [0.1.1] - 2026-12-17

Usability and reliability fix release for the desktop and Android shells after the first
public release.

### Added

- **Desktop title bars**: Tauri now shows the custom title bar on the home screen as well
  as the reader, with dragging, settings, and minimize/maximize/close controls; iced uses
  the same custom title bar design instead of native window decorations.
- **Android test builds**: `scripts/build-apk.ps1 -TestBuild` builds a separately installed
  `com.ofdbox.reader.test` package labelled "OFDBox Reader Test".

### Changed

- **Thumbnails**: iced renders thumbnail CPU rasterization on a dedicated thread so it can
  overlap page parsing and body interaction, and shortens the between-thumbnail idle wait
  from 250 ms to 10 ms.

### Fixed

- Desktop file picker on Windows/Tauri could show no selectable files because the dialog
  filter was passed as `*/*`; platform-appropriate filters are now used.
- iced could stall on image-heavy documents: the idle prefetcher looped over two pages
  because the display core keeps only one compacted plan, permanently blocking pending
  thumbnails and delaying page commands.
- Tauri's home screen had no title bar or window controls, so the window could not be
  dragged or closed before opening a document.
- Android DOCX layout could add extra pages or a blank page because bundled fallback fonts
  were missing Latin faces and Calibri/Cambria aliases; the bundled font set now mirrors
  the web aliases and gives Latin runs their expected metrics.
- The release workflow now uploads only the final signed APK and ignores intermediate
  alignment artifacts.

## [0.1.0] - 2026-12-17

First public release of OFDBox Reader: iced desktop, Tauri 2 desktop and Android shells,
the web build, and the batch CLI over the shared Rust display core.

### Added

- **PDF**: lazy `hayro-syntax` reader with memory-mapped opening, password-protected
  documents, document outlines (explicit and named destinations, `/GoTo` actions, nested
  entries) and embedded file attachments.
- **UI**: browse tabs for thumbnails, outline, attachments and bookmarks; attachments list
  with a save/download action on Tauri and web; page navigation, zoom/fit modes, themes,
  continuous and single-page scrolling.
- **Search and selection**: streaming page-by-page search with highlight rectangles, text
  selection and copy, and hit testing.
- **Fonts**: bundled CJK fallback faces and system font matching, including lazy on-demand
  loading for the web build.
- **Desktop and mobile**: iced desktop app with GPU tiles; Tauri 2 app for Windows and
  Linux (NSIS, `.deb`, `.AppImage`) and Android (APK); shared Svelte 5 UI.
- **CLI**: batch conversion between OFD, PDF, DOCX and PNG, DOCX normalization, PDF→OFD
  vector mode and page-text JSON dumps.
- **CI and release**: formatting, clippy and workspace tests with Linux and Windows fonts;
  wasm and web checks; manual Android workflow; tag-driven release pipeline that verifies
  versions/changelog and builds all desktop, Android and web artifacts.

### Changed

- The PDF backend uses only `hayro-syntax`; the optional `lopdf` backend was removed from
  the reader.
- The workspace MSRV is Rust 1.92 (required by `hayro-syntax`) and the UI needs Node.js 22.

### Fixed

- PDF password failures are classified as password-required or password-incorrect instead
  of a generic parse error.
- Android builds invoke the `cargo-tauri` subcommand required by Gradle, and the release
  pipeline collects Linux Tauri packages even when only the root Cargo target directory
  exists.
- Desktop window titles strip the cache-name prefix on documents restored from a content
  URI; document tile generations no longer repeat cached tile URLs across documents or
  reloads.

### Notes

- Release signing for Android uses repository secrets (`ANDROID_KEYSTORE_BASE64`,
  `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`); without them a manual dry run builds
  a debug APK.
- PDF handling in the hayro reader is still being completed for some optional features
  (see `docs/configuration.md` and the folio notes on inline images, shading patterns and
  complex colour spaces).
- The first release of the `ofdbox-folio` dependency used here is 0.1.1.

[0.4.0]: https://github.com/ofdbox/ofdbox-reader/releases/tag/v0.4.0
[0.3.1]: https://github.com/ofdbox/ofdbox-reader/releases/tag/v0.3.1
[0.3.0]: https://github.com/ofdbox/ofdbox-reader/releases/tag/v0.3.0
[0.2.1]: https://github.com/ofdbox/ofdbox-reader/releases/tag/v0.2.1
[0.2.0]: https://github.com/ofdbox/ofdbox-reader/releases/tag/v0.2.0
[0.1.2]: https://github.com/ofdbox/ofdbox-reader/releases/tag/v0.1.2
[0.1.1]: https://github.com/ofdbox/ofdbox-reader/releases/tag/v0.1.1
[0.1.0]: https://github.com/ofdbox/ofdbox-reader/releases/tag/v0.1.0
