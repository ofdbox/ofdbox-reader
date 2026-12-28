# OFDBox Reader

OFDBox Reader is a local-first document reader and converter for **OFD**, **PDF**, **DOCX**,
**PPTX** and **Markdown**. It puts one Rust display/rendering core behind several frontends:

- **iced desktop** (native, GPU tiles shared with the renderer)
- **Tauri 2 desktop** (Windows NSIS installer, Linux `.deb` / `.AppImage`)
- **Android** (Tauri 2, signed or debug APK)
- **Web** (wasm engine + static frontend)
- **CLI** (batch conversion and page-text dumps)

## Capabilities

- OFD, PDF, DOCX and PPTX reading: OFD/PDF pages load lazily, DOCX is read into Flow IR, and
  PPTX slides are composed and typeset when opened; Markdown imports through the flow layout engine
- Browse panels with thumbnails, document outline, embedded attachments (list, save/download),
  bookmarks and streaming search with page highlights
- One-page and continuous scrolling, zoom/fit modes, themes and keyboard navigation
- Presentation mode: full-window single-page slideshow for every page-based document, with
  desktop/mobile entry points, keyboard/mouse/touch navigation, a toggleable HUD, immersive
  mobile presentation and state-preserving exit
- Password-protected PDFs, with separate wrong-password and password-required states
- Bundled CJK fallback faces and system/bundled font matching (see [font coverage](docs/font-coverage.md))
- Batch conversion between OFD, PDF, DOCX, PPTX, PNG and text dumps through the CLI

PDFs are read with folio's lazy `hayro-syntax` backend (no `lopdf` dependency in the reader).
Outlines and embedded file attachments are read from the PDF catalog.

## Repository layout

```text
crates/
  ofdbox-reader-core/     document session, rendering scheduler, search/selection, attachments
  ofdbox-reader-view/     display core: fixed layout, tile pipeline, rasterizers
  ofdbox-reader-engine/   native engine port for the Tauri document thread
  ofdbox-reader-wasm/     wasm-bindgen engine for the web build
  ofdbox-reader-cli/      batch converter and dump tool
desktop/                  iced desktop application
src-tauri/                Tauri 2 shell (desktop and Android)
ui/                       shared Svelte 5 + TypeScript frontend (desktop, mobile, web)
docs/                     architecture, configuration, design and platform notes
scripts/                  wasm/APK/web build and verification scripts
deploy/                   web deployment notes and provisioning
```

## Building

### Prerequisites

- **Rust 1.92+** (`rust-toolchain.toml` selects stable; the `wasm32-unknown-unknown` target is
  required for the web build and the UI artifact)
- **Node.js 22** and npm for the UI
- **Tauri CLI** (`cargo install tauri-cli --version 2.12.6`, providing `cargo-tauri`) for the
  Tauri shell and Android builds
- **wasm-bindgen CLI 0.2.129** (`cargo install wasm-bindgen-cli --version 0.2.129`) for
  `scripts/build-wasm.ps1`
- **Android**: JDK 17, Android SDK (compileSdk 37) and NDK, with `JAVA_HOME`, `ANDROID_HOME`
  and `ANDROID_NDK_HOME` set
- **Linux desktop**: the WebKitGTK/GTK development packages and WebKit2GTK 4.1 used by Tauri
  (the list is in `.github/workflows/release.yml`)

### Web build

```powershell
pwsh scripts/build-wasm.ps1        # build the wasm engine and generate ui/src/engine/pkg
npm ci --prefix ui
npm run build --prefix ui          # static site in ui/dist
```

Deployment notes are in [deploy/README.md](deploy/README.md).

### Desktop

The iced app builds directly against the workspace:

```powershell
cargo run -p ofdbox-reader-desktop --release -- path/to/document.ofd
```

The Tauri shell reads the built `ui/dist`:

```powershell
# after the web build above
cargo tauri build --bundles nsis --ci                          # Windows installer
cargo tauri build --bundles deb,appimage --ci                  # Linux packages
```

### Android

With `ui/public` fonts, the wasm package and `ui/dist` prepared by the web build:

```powershell
pwsh scripts/build-apk.ps1                         # signed release APK when a keystore is provided
pwsh scripts/build-apk.ps1 -DebugBuild             # local test APK with the Android debug key
```

The signed APK is written to `.dsh-build/apk-out/ofdbox-reader-<version>-<abi>.apk`. Use
`-Keystore`, `-KeystorePassword` and `-KeyAlias` for a release key; the manual Android
workflow can also build with repository secrets.

Local debug builds (`-DebugBuild`, or any Gradle `debug` build) use the Android debug key and
always get the test identity: application id `com.ofdbox.reader.test` and launcher label
`OFDBox Reader Test`, so they install next to the release app. The output is
`ofdbox-reader-test-<version>-<abi>.apk`. `-TestBuild` applies the same test identity to a
release build signed with the development keystore.

### CLI

```powershell
cargo run -p ofdbox-reader-cli -- convert input.ofd --to png -o out
cargo run -p ofdbox-reader-cli -- convert input.pdf --to ofd --vector
cargo run -p ofdbox-reader-cli -- convert input.docx --to pdf
cargo run -p ofdbox-reader-cli -- convert input.pptx --to pdf
cargo run -p ofdbox-reader-cli -- dump-pages input.ofd --out pages.json
```

## Release artifacts

Tags matching `v*` run `.github/workflows/release.yml`, which verifies the workspace and
builds:

| Artifact | Platform |
|---|---|
| `ofdbox-reader-<version>-windows-x64-tauri-setup.exe` | Tauri desktop, Windows |
| `ofdbox-reader-<version>-linux-x64-tauri.deb`, `ofdbox-reader-<version>-linux-x64-tauri.AppImage` | Tauri desktop, Linux |
| `ofdbox-reader-<version>-windows-x64-iced.zip` | iced desktop, Windows |
| `ofdbox-reader-<version>-linux-x64-iced.tar.gz` | iced desktop, Linux |
| `ofdbox-reader-<version>-aarch64.apk` | Android (arm64) |
| `ofdbox-reader-<version>-web.tar.gz` | Web static bundle |

The release job also publishes the GitHub release with `CHANGELOG.md` as notes.

Linux release artifacts are built on Ubuntu 24.04 (glibc 2.39 baseline) so they run on Ubuntu
24.04 and WSL Ubuntu 24.04 without a newer glibc.

## Documentation

- [Architecture](docs/architecture.md)
- [Configuration and environment overrides](docs/configuration.md)
- [Font coverage](docs/font-coverage.md)
- [Web/mobile stack](docs/mobile-web-stack.md)
- [Mobile design spec](docs/mobile-design-spec.md)
- [UI platform options](docs/ui-platform-options.md)

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE) at your option.
