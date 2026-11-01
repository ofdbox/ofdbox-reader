# desktop-iced (prototype)

Goal: validate that **opening a document and rendering pages with wgpu** works on an iced desktop
app, while **sharing iced's wgpu 27 device** (zero-copy). Minimal UI on purpose.
The existing `desktop` crate (Dioxus/wry) is left untouched.

## Run

```powershell
cargo run -p ofdbox-reader-desktop-iced
```

Click **Open file** to pick a document (`.ofd` / `.pdf` / `.docx`), or pass one on the command line:
`-- <path> [start page]`.

Toolbar: Open file / Previous page / Next page / Zoom in / Zoom out / **GPU toggle**
(on = GPU, off = forced CPU).

Keyboard: `Left`/`PageUp` previous page, `Right`/`PageDown`/`Space`/`Enter` next page,
`+`/`-` zoom, `r` reopen.

## Threading model

`ViewCore` holds a `DocumentSource` that is **not `Send`**, so it cannot be moved across threads.
A long-lived **document thread** owns it and the UI talks to it over channels:

```text
UI thread (iced)                                  document thread
  ├── Open / LoadPage commands ───────────────►  read file, open_bytes, page() parsing
  └── ◄──────────── WorkerEvent(Arc<Page>)        returns parsed pages (stale ones dropped)
```

- Opening a document and parsing a page (~100 ms locally) never block the UI thread;
- results from a previous page arriving late are dropped by page index;
- the UI keeps rendering with `Arc<Page>` while the worker parses the next page.

Still executed on the UI thread:

| Work | Cost | Notes |
|---|---|---|
| wgpu page render (`Primitive::prepare`) | 12–24 ms warm, ~1 s on first run | first run compiles shaders; afterwards the driver cache kicks in |
| CPU fallback render (`vello_cpu`) | 50–400 ms | only for pages the wgpu backend cannot handle |
| File dialog | user time | native modal dialog |

Page texture DPI is **quantized to 16-DPI buckets**, so resizing the window does not re-render the
page on every frame.

## Render pipeline (zero-copy)

```text
iced's wgpu 27 device/queue
  └─ WgpuContext::from_device_queue(iced_device, iced_queue)   ← shares iced's device
       └─ WgpuBackend::render_region                            ← folio's wgpu compute backend
            └─ WgpuTarget texture (Rgba8Unorm, page result)
                 └─ iced custom shader primitive: fullscreen quad samples it into iced's target
```

- No CPU readback anywhere (`read_rgba` is not used);
- the page texture is rebuilt only on page change / zoom / window resize / backend switch;
- every frame is a single textured quad.

## When does it fall back to CPU?

Decided by `scene_supported_with(scene, &backend.capabilities())` in `ofdbox-reader-view`,
i.e. by what folio's wgpu backend actually declares:

| Content | wgpu backend | Handling |
|---|---|---|
| solid fills, strokes, linear gradients, clips, text outlines | yes | GPU |
| images | yes (`images: true`) | GPU |
| radial gradients | no (flattened to a solid color) | whole page falls back to CPU |
| gradient-filled text | no | CPU fallback |
| gradient strokes | no | CPU fallback |

Note: the Fixed IR has no blend-mode field (PDF blend modes are not preserved while building the IR),
so blend modes are not a real gap here. The only remaining gaps are radial gradients and
non-solid text/stroke paints; closing them requires work in folio's wgpu backend.

## folio wgpu27 support

folio selects the wgpu major version via features: `gpu27` / `gpu30` (exactly one, both is a
`compile_error`). `ofdbox-reader-view` mirrors that:

```toml
# crates/ofdbox-reader-view/Cargo.toml
wgpu   = ["wgpu30"]                                    # backward-compatible alias
wgpu30 = ["ofdbox-folio/gpu30", "dep:wgpu"]
wgpu27 = ["ofdbox-folio/gpu27", "dep:wgpu27"]
```

`desktop-iced` uses `features = ["wgpu27"]`, matching iced 0.14's wgpu 27.

## Screenshots

Empty state:

![empty](shot_empty.png)

GPU rendering (Multiple.ofd page 3, zero-copy):

![gpu](shot_gpu.png)

Forced CPU rendering (same page, vello_cpu):

![cpu](shot_cpu.png)

Pages with images also go through the GPU backend (Multiple.ofd page 1 / an invoice with 3 images):

![image gpu](shot_image_gpu.png)

![invoice gpu](shot_invoice_gpu.png)

## Measurements (Multiple.ofd / invoice, window 1100×820)

| Page | Backend | Size | Time |
|---|---|---|---|
| Multiple page 3 | GPU (zero-copy) | 778×1100 @94 DPI | **12–24 ms** |
| Multiple page 3 | CPU (vello_cpu) | 778×1100 @94 DPI | **50–56 ms** |
| Multiple page 1 (has an image) | GPU (zero-copy) | 778×1100 @94 DPI | ~70 ms |
| invoice with 3 images | GPU (zero-copy) | 1626×1084 @196 DPI | ~385 ms |

> The first GPU render includes shader compilation (~1 s); afterwards the driver cache applies.
> Numbers come from a `dev` profile. The earlier 2–3 s figures measured through
> `WgpuRasterizer::rasterize` were dominated by **CPU readback**, not rendering — with zero-copy,
> GPU is roughly 3× faster than the CPU backend.

## Takeaways

1. End-to-end path works: open (button or CLI) → folio wgpu backend sharing iced's device →
   custom shader primitive blits the texture, no readback;
2. wgpu version mismatch is solved (folio `gpu27` + reader-view `wgpu27`);
3. zero-copy GPU rendering is ~3× faster than vello_cpu; pages with images also use the GPU;
4. document parsing runs on a background thread; page rendering is still on the UI thread
   (12–24 ms warm) — good enough for page-at-a-time rendering, but tiling is the next step;
5. Next: tile queue + scrolling/zooming (port the `web_tiles` approach to textures), then a full UI.
