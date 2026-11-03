use dioxus::prelude::*;

use ofdbox_reader_core::TextPosition;
use ofdbox_reader_view::{
    TILE_PX, TileKey, dpi_bucket, page_device_size, tile_range, tile_size, tile_uri_at,
};

use crate::ReaderHandle;
use crate::theme::{COLUMN_PAD, PAGE_GAP, STAGE_PAD};
use crate::use_reader::page_display_size;

/// Props of the page display area.
#[derive(Props, Clone, PartialEq)]
pub struct PageStageProps {
    /// Reader state for hit testing and selection.
    pub reader: ReaderHandle,
    /// Current page image (data URL); empty in tile mode.
    pub url: Option<String>,
    /// Whether a render is in progress.
    pub loading: bool,
    /// Error text.
    pub error: Option<String>,
    /// Whether to show the empty state.
    pub empty: bool,
    /// Retry action for the error state.
    #[props(default)]
    pub on_retry: Option<EventHandler<()>>,
}

/// Drag-selection state: anchor and current focus.
#[derive(Clone, Copy, PartialEq)]
struct Drag {
    anchor: TextPosition,
    focus: TextPosition,
}

/// Prefetch margin (CSS px): fetch tiles beyond the visible area so scrolling never shows blanks.
///
/// The JS scroll tracker quantizes by a similar amount (96px in `track_scroll`);
/// the quantization step must stay below this margin or fast scrolling shows blank strips.
const TILE_PREFETCH: f64 = 256.0;

/// Position of one tile inside the page box (CSS px relative to the page top-left).
#[derive(Clone, PartialEq, Debug)]
struct TileSpec {
    /// Cache key (page/DPI/column/row).
    tile: TileKey,
    /// Dioxus list key.
    key: String,
    /// Tile URL; empty on the web until the blob is ready (this tile is skipped).
    url: String,
    /// Left offset.
    left: f64,
    /// Top offset.
    top: f64,
    /// Width.
    width: f64,
    /// Height.
    height: f64,
}

impl TileSpec {
    /// Absolute positioning style.
    ///
    /// Each side is grown by 0.5px: with fractional device pixel ratios, adjacent tiles
    /// positioned on sub-pixels leave hairline gaps; the page box clips the overhang.
    fn style(&self) -> String {
        format!(
            "left:{:.2}px;top:{:.2}px;width:{:.2}px;height:{:.2}px;",
            self.left,
            self.top,
            self.width + 0.5,
            self.height + 0.5
        )
    }
}

/// Source of tile URLs.
enum TileUrlSource<'a> {
    /// Desktop: custom protocol (`http://ofdbox.localhost/tile` on Windows).
    Http(&'a str),
    /// Web: blob URLs rasterized in wasm.
    Blob,
}

/// Common parameters for one tile computation.
struct TileContext<'a> {
    /// Horizontal scroll offset (CSS px).
    scroll_left: f64,
    /// Vertical scroll offset (CSS px).
    scroll_top: f64,
    /// Viewport size (CSS px, including padding).
    client: (f64, f64),
    /// Device pixel ratio.
    dpr: f64,
    /// Render DPI (quantized to an integer bucket).
    dpi: u32,
    /// Tile URL source.
    url_source: TileUrlSource<'a>,
    /// Content generation.
    generation: u64,
}

/// Position and display size of one page inside the scrolled content.
#[derive(Clone, Copy, Debug)]
struct PageBox {
    /// Page index.
    page: usize,
    /// Page size in millimeters.
    mm: (f64, f64),
    /// Display size in CSS px.
    size: (f64, f64),
    /// Top edge (scroll-content coordinates, CSS px).
    top: f64,
    /// Left edge (scroll-content coordinates, CSS px).
    left: f64,
}

/// Compute each page position for the current view; single-page mode returns only the current page.
fn page_boxes(
    page_sizes: &[(f64, f64)],
    zoom: f64,
    client: (f64, f64),
    continuous: bool,
    current: usize,
    page_size: (f64, f64),
    display: (f64, f64),
) -> Vec<PageBox> {
    let available = (client.0 - 2.0 * STAGE_PAD).max(0.0);
    if continuous {
        let mut boxes = Vec::with_capacity(page_sizes.len());
        let mut top = STAGE_PAD + COLUMN_PAD;
        for (index, page) in page_sizes.iter().copied().enumerate() {
            let size = page_display_size(zoom, page);
            let left = STAGE_PAD + ((available - size.0) / 2.0).max(0.0);
            boxes.push(PageBox {
                page: index,
                mm: page,
                size,
                top,
                left,
            });
            top += size.1 + PAGE_GAP;
        }
        boxes
    } else {
        let left = STAGE_PAD + ((available - display.0) / 2.0).max(0.0);
        vec![PageBox {
            page: current,
            mm: page_size,
            size: display,
            top: STAGE_PAD,
            left,
        }]
    }
}

/// Compute the tile grid of one page intersecting "viewport + prefetch margin".
///
/// Returns `(page device pixel size, (col0, col1, row0, row1))`; `None` when disjoint.
fn page_tile_grid(
    ctx: &TileContext<'_>,
    page_mm: (f64, f64),
    page_css: (f64, f64),
    page_top: f64,
    page_left: f64,
) -> Option<((u32, u32), (u32, u32, u32, u32))> {
    if page_css.0 <= 0.0 || page_css.1 <= 0.0 || ctx.dpr <= 0.0 {
        return None;
    }

    // Viewport range in page-local coordinates, expanded by the prefetch margin.
    let x0 = ctx.scroll_left - page_left - TILE_PREFETCH;
    let x1 = ctx.scroll_left + ctx.client.0 - page_left + TILE_PREFETCH;
    let y0 = ctx.scroll_top - page_top - TILE_PREFETCH;
    let y1 = ctx.scroll_top + ctx.client.1 - page_top + TILE_PREFETCH;
    if x1 <= 0.0 || y1 <= 0.0 || x0 >= page_css.0 || y0 >= page_css.1 {
        return None;
    }

    let device = page_device_size(page_mm, f64::from(ctx.dpi));
    let px0 = (x0.max(0.0) * ctx.dpr).floor().max(0.0) as u32;
    let py0 = (y0.max(0.0) * ctx.dpr).floor().max(0.0) as u32;
    let px1 = (x1.min(page_css.0) * ctx.dpr).ceil().max(0.0) as u32;
    let py1 = (y1.min(page_css.1) * ctx.dpr).ceil().max(0.0) as u32;
    let range = tile_range(device, (px0, py0, px1, py1))?;
    Some((device, range))
}

/// Compute the tiles one page needs right now.
///
/// Only tiles intersecting "viewport + prefetch margin" are returned; positions are page-local
/// CSS coordinates and the browser lays out and scrolls the page box, so tiles never move.
fn page_tiles(
    ctx: &TileContext<'_>,
    page: usize,
    page_mm: (f64, f64),
    page_css: (f64, f64),
    page_top: f64,
    page_left: f64,
) -> Vec<TileSpec> {
    let Some((device, (col0, col1, row0, row1))) =
        page_tile_grid(ctx, page_mm, page_css, page_top, page_left)
    else {
        return Vec::new();
    };

    let mut tiles = Vec::with_capacity(((col1 - col0 + 1) * (row1 - row0 + 1)) as usize);
    for row in row0..=row1 {
        for col in col0..=col1 {
            let (width, height) = tile_size(device, col, row);
            let tile = TileKey::new(page, ctx.dpi, col, row);
            let url = match ctx.url_source {
                TileUrlSource::Http(base) => tile_uri_at(base, &tile, ctx.generation),
                // Skip tiles whose blob is not rasterized yet; a later repaint fills them in.
                TileUrlSource::Blob => match crate::web_tiles::url(&tile) {
                    Some(url) => url,
                    None => continue,
                },
            };
            tiles.push(TileSpec {
                tile,
                key: format!("{page}/{}/{col}/{row}", ctx.dpi),
                url,
                left: f64::from(col * TILE_PX) / ctx.dpr,
                top: f64::from(row * TILE_PX) / ctx.dpr,
                width: f64::from(width) / ctx.dpr,
                height: f64::from(height) / ctx.dpr,
            });
        }
    }
    tiles
}

/// Device pixel cap for whole-page rendering on the web.
///
/// A whole-page pass is cheaper than re-traversing the scene per tile, but it is a single
/// blocking job: on wasm a complex newspaper page (about 7.3 Mpx at 160 DPI) takes roughly
/// 0.5-1.1 s, which freezes the UI. Pages above this cap use progressive, time-sliced tiles
/// instead; pages up to about A4 at 160 DPI (2.5 Mpx, ~130 ms in wasm SIMD) still use one
/// whole-page pass.
const WEB_PAGE_PIXEL_LIMIT: u64 = 3_000_000;

/// Page-image DPI cap, kept in sync with `web_tiles::PAGE_IMAGE_DPI_CAP`.
const WEB_PAGE_DPI_CAP: u32 = 160;

/// Whether this page should use whole-page rendering on the web.
fn web_page_image_ok(page_mm: (f64, f64), dpi: u32) -> bool {
    // The renderer clamps the page-image DPI as well; use the same value here so the
    // decision and the actual render agree.
    let dpi = dpi.min(WEB_PAGE_DPI_CAP);
    let (width, height) = page_device_size(page_mm, f64::from(dpi));
    u64::from(width) * u64::from(height) <= WEB_PAGE_PIXEL_LIMIT
}

/// Plan the currently visible pages/tiles as jobs, sorted by distance to the viewport center.
///
/// Far items go first and near items last, so the LIFO stack pops the nearest tiles first.
///
/// Only pages near the viewport are planned, and whole-page jobs are capped at
/// [`crate::web_tiles::MAX_BLOB_PAGES`]: planning more pages than the blob cache holds makes
/// it evict a page that is still planned, so the next frame renders it again (endless loop).
fn plan_web_jobs(ctx: &TileContext<'_>, boxes: &[PageBox]) -> Vec<crate::web_tiles::Job> {
    use crate::web_tiles::{Job, MAX_BLOB_PAGES};
    if !matches!(ctx.url_source, TileUrlSource::Blob) {
        return Vec::new();
    }
    let center_x = ctx.scroll_left + ctx.client.0 / 2.0;
    let center_y = ctx.scroll_top + ctx.client.1 / 2.0;
    // Only pages near the viewport need jobs; planning every page made large documents
    // plan and evict the same page images forever in continuous mode.
    let view = (
        ctx.scroll_left - ctx.client.0 * 0.25,
        ctx.scroll_top - ctx.client.1 * 0.25,
        ctx.scroll_left + ctx.client.0 * 1.25,
        ctx.scroll_top + ctx.client.1 * 1.25,
    );
    let mut jobs: Vec<(f64, Job)> = Vec::new();
    for page in boxes {
        let right = page.left + page.size.0;
        let bottom = page.top + page.size.1;
        if right < view.0 || page.left > view.2 || bottom < view.1 || page.top > view.3 {
            continue;
        }
        if web_page_image_ok(page.mm, ctx.dpi) {
            let cx = page.left + page.size.0 / 2.0;
            let cy = page.top + page.size.1 / 2.0;
            jobs.push((
                distance(cx, cy, center_x, center_y),
                Job::Page {
                    page: page.page as u32,
                    dpi: ctx.dpi,
                },
            ));
            continue;
        }
        let Some((_, (col0, col1, row0, row1))) =
            page_tile_grid(ctx, page.mm, page.size, page.top, page.left)
        else {
            continue;
        };
        for row in row0..=row1 {
            for col in col0..=col1 {
                let cx =
                    page.left + (f64::from(col * TILE_PX) + f64::from(TILE_PX) / 2.0) / ctx.dpr;
                let cy = page.top + (f64::from(row * TILE_PX) + f64::from(TILE_PX) / 2.0) / ctx.dpr;
                jobs.push((
                    distance(cx, cy, center_x, center_y),
                    Job::Tile(TileKey::new(page.page, ctx.dpi, col, row)),
                ));
            }
        }
    }
    jobs.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    // Keep only the nearest whole-page jobs (the list is far-to-near, so walk from the end).
    if jobs
        .iter()
        .filter(|(_, job)| matches!(job, Job::Page { .. }))
        .count()
        > MAX_BLOB_PAGES
    {
        let mut budget = MAX_BLOB_PAGES;
        let mut kept = Vec::with_capacity(jobs.len());
        for (distance, job) in jobs.into_iter().rev() {
            let keep = match &job {
                Job::Page { .. } => {
                    if budget > 0 {
                        budget -= 1;
                        true
                    } else {
                        false
                    }
                }
                Job::Tile(_) => true,
            };
            if keep {
                kept.push((distance, job));
            }
        }
        kept.reverse();
        jobs = kept;
    }
    jobs.into_iter().map(|(_, job)| job).collect()
}

fn distance(x: f64, y: f64, center_x: f64, center_y: f64) -> f64 {
    ((x - center_x).powi(2) + (y - center_y).powi(2)).sqrt()
}

/// Current page size in millimeters: prefer the rendered result, fall back to the size table.
fn effective_page_size(reader: ReaderHandle, current: usize) -> (f64, f64) {
    let (width, height) = (reader.page_size)();
    if width > 0.0 && height > 0.0 {
        return (width, height);
    }
    (reader.page_sizes)()
        .get(current)
        .copied()
        .filter(|(width, height)| *width > 0.0 && *height > 0.0)
        .unwrap_or((210.0, 297.0))
}

/// Measure the page-area size and device pixel ratio, and keep it updated on window resize.
fn measure_stage(mut reader: ReaderHandle, mut dpr: Signal<Option<f64>>) {
    spawn(async move {
        let mut eval = document::eval(
            r#"const stage = document.querySelector('.stage');
if (!stage) { dioxus.send(''); } else {
  const report = () => {
    const style = getComputedStyle(stage);
    const padX = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
    const padY = parseFloat(style.paddingTop) + parseFloat(style.paddingBottom);
    const width = stage.clientWidth - padX;
    const height = stage.clientHeight - padY;
    if (width > 0 && height > 0) {
      dioxus.send(`${width} ${height} ${window.devicePixelRatio || 1}`);
    }
  };
  report();
  new ResizeObserver(report).observe(stage);
}"#,
        );
        while let Ok(text) = eval.recv::<String>().await {
            let mut parts = text.split_whitespace();
            let (Some(width), Some(height)) = (parts.next(), parts.next()) else {
                continue;
            };
            if let (Ok(width), Ok(height)) = (width.parse::<f64>(), height.parse::<f64>()) {
                reader.set_stage_size((width, height));
            }
            if let Some(scale) = parts.next().and_then(|value| value.parse::<f64>().ok())
                && scale.is_finite()
                && scale > 0.0
            {
                dpr.set(Some(scale));
            }
        }
    });
}

/// Track the `.stage` scroll offset; the order is fixed as `(left, top)`.
///
/// A long-lived eval listens for scroll in JS and reports after rAF merging: tile planning
/// and continuous-view lazy loading share this scroll data, avoiding a Rust round-trip per event.
/// and no Rust round-trip per scroll event.
fn track_scroll(mut scroll: Signal<(f64, f64)>) {
    spawn(async move {
        let mut eval = document::eval(
            r#"const stage = document.querySelector('.stage');
if (!stage) { dioxus.send(''); } else {
  let lastTop = -1e9;
  let lastLeft = -1e9;
    const report = () => {
    const left = stage.scrollLeft;
    const top = stage.scrollTop;
    if (Math.abs(top - lastTop) < 96 && Math.abs(left - lastLeft) < 96) return;
    lastTop = top;
    lastLeft = left;
    dioxus.send(`${left} ${top}`);
  };
  stage.addEventListener('scroll', () => requestAnimationFrame(report), { passive: true });
  report();
}"#,
        );
        while let Ok(text) = eval.recv::<String>().await {
            let mut parts = text.split_whitespace();
            let (Some(left), Some(top)) = (parts.next(), parts.next()) else {
                continue;
            };
            if let (Ok(left), Ok(top)) = (left.parse::<f64>(), top.parse::<f64>()) {
                // The order must match `TileContext` scroll_left/scroll_top.
                scroll.set((left, top));
            }
        }
    });
}

/// Page display area shared by desktop and mobile.
#[component]
pub fn PageStage(props: PageStageProps) -> Element {
    let PageStageProps {
        reader,
        url,
        loading,
        error,
        empty,
        on_retry,
    } = props;

    let mut drag = use_signal(|| None::<Drag>);
    let dpr = use_signal(|| None::<f64>);
    let scroll = use_signal(|| (0.0_f64, 0.0_f64));
    // Anti-loop counter for tile rasterization: bounded passes per viewport.
    let tile_passes = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(0u32)));
    let tile_pass_key =
        use_hook(|| std::rc::Rc::new(std::cell::Cell::new((0i64, 0i64, 0usize, 0i64))));
    use_hook(move || measure_stage(reader, dpr));
    use_hook(move || track_scroll(scroll));

    let count = (reader.page_count)();
    let current = (reader.current_page)();
    let loading_message = (reader.loading_message)();
    let page_size = effective_page_size(reader, current);
    let highlights = (reader.selection_rects)();
    let zoom = (reader.zoom)();
    let stage = (reader.stage_size)();
    let continuous = (reader.continuous)();
    let page_urls = (reader.page_urls)();
    let page_sizes = (reader.page_sizes)();
    let scroll_pos = scroll();
    let scale = dpr();

    // Before the page area is measured, fall back to percentages; switch to pixels afterwards.
    let measured = stage.0 > 1.0 && stage.1 > 1.0;
    let display = page_display_size(zoom, page_size);
    let page_style = if measured {
        format!("width:{:.1}px;height:{:.1}px;", display.0, display.1)
    } else {
        "width:100%;".to_owned()
    };

    // The viewport size includes the `.stage` padding: scroll offsets start at the padding edge.
    let client = (stage.0 + 2.0 * STAGE_PAD, stage.1 + 2.0 * STAGE_PAD);

    // Tile rendering: custom protocol on desktop, wasm blobs on the web.
    let tile_base = (reader.tile_base)();
    let web_tiles_on = (reader.web_tiles)();
    let generation = (reader.tile_generation)();
    // Read the blob version so a new tile triggers a repaint.
    let _blob_epoch = (reader.tile_blob_epoch)();
    let tiles_on = (tile_base.is_some() || web_tiles_on) && scale.is_some_and(|scale| scale > 0.0);
    let tile_ctx = scale.filter(|_| tiles_on).map(|dpr| TileContext {
        scroll_left: scroll_pos.0,
        scroll_top: scroll_pos.1,
        client,
        dpr,
        dpi: dpi_bucket(96.0 * zoom * dpr),
        url_source: match tile_base.as_deref() {
            Some(base) => TileUrlSource::Http(base),
            None => TileUrlSource::Blob,
        },
        generation,
    });

    // Per-page positions inside the scrolled content, shared by rendering and web tile rasterization.
    let boxes = page_boxes(
        &page_sizes,
        zoom,
        client,
        continuous,
        current,
        page_size,
        display,
    );

    // Web: whole-page rendering at low zoom, tiles once zoomed in.
    let web_dpi = tile_ctx.as_ref().map(|ctx| ctx.dpi);
    let web_page_image = |page: usize, mm: (f64, f64)| -> Option<String> {
        match (web_tiles_on, web_dpi) {
            (true, Some(dpi)) if web_page_image_ok(mm, dpi) => {
                crate::web_tiles::page_url(page, dpi)
            }
            _ => None,
        }
    };

    // Whole-page image / tiles of the current page in single-page mode.
    let single_page_image = boxes
        .first()
        .and_then(|page| web_page_image(page.page, page.mm));
    let single_tiles = match &tile_ctx {
        Some(ctx) if measured && count > 0 && single_page_image.is_none() => boxes
            .first()
            .map(|page| page_tiles(ctx, page.page, page.mm, page.size, page.top, page.left))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let to_page = move |x: f64, y: f64| -> Option<(f64, f64)> {
        let (width, height) = display;
        let (page_width, page_height) = page_size;
        if width <= 0.0 || height <= 0.0 || page_width <= 0.0 || page_height <= 0.0 {
            return None;
        }
        Some((x / width * page_width, y / height * page_height))
    };

    let update_selection = move |state: Drag| {
        let mut reader = reader;
        if let Ok(text) = reader.selection_text_between(state.anchor, state.focus) {
            reader.selected_text.set(Some(text));
        }
        if let Ok(pages) = reader.selection_rects_between(state.anchor, state.focus) {
            let rects = pages
                .into_iter()
                .find(|(page, _)| *page == current)
                .map(|(_, rects)| rects)
                .unwrap_or_default();
            reader.selection_rects.set(rects);
        }
    };

    // Non-tile mode: continuous view lazily loads whole-page images by scroll position.
    use_effect(move || {
        let (_, top) = (scroll)();
        if (reader.loading_message)().is_some()
            || (reader.tile_base)().is_some()
            || !(reader.continuous)()
        {
            return;
        }
        let sizes = (reader.page_sizes)();
        let zoom = (reader.zoom)();
        let view = (reader.stage_size)().1 + 2.0 * STAGE_PAD;
        if view <= 0.0 || sizes.is_empty() {
            return;
        }
        // Accumulate real display heights to find pages intersecting the viewport (one extra page).
        let mut y = PAGE_GAP;
        let mut first = usize::MAX;
        let mut last = 0_usize;
        for (index, page) in sizes.iter().enumerate() {
            let (_, height) = page_display_size(zoom, *page);
            let page_top = y;
            let page_bottom = y + height;
            if page_bottom >= top - view && page_top <= top + view * 2.0 {
                if first == usize::MAX {
                    first = index;
                }
                last = index;
            }
            y = page_bottom + PAGE_GAP;
        }
        if first != usize::MAX {
            let mut reader = reader;
            reader.render_pages(first.saturating_sub(1), last + 1);
        }
    });

    // Web: hand the visible tiles to wasm for rasterization; bump the version on new images.
    use_effect(move || {
        if !(reader.web_tiles)() || (reader.loading_message)().is_some() {
            return;
        }
        // Subscribe to the blob version: the next batch is handled after each rasterization round.
        let _ = (reader.tile_blob_epoch)();
        let Some(scale) = (dpr)().filter(|scale| *scale > 0.0) else {
            return;
        };
        let stage = (reader.stage_size)();
        if stage.0 <= 1.0 || stage.1 <= 1.0 {
            return;
        }
        let current = (reader.current_page)();
        let page_size = effective_page_size(reader, current);
        let zoom = (reader.zoom)();
        let continuous = (reader.continuous)();
        let page_sizes = (reader.page_sizes)();
        let (scroll_left, scroll_top) = (scroll)();
        let client = (stage.0 + 2.0 * STAGE_PAD, stage.1 + 2.0 * STAGE_PAD);
        let display = page_display_size(zoom, page_size);
        let boxes = page_boxes(
            &page_sizes,
            zoom,
            client,
            continuous,
            current,
            page_size,
            display,
        );
        let ctx = TileContext {
            scroll_left,
            scroll_top,
            client,
            dpr: scale,
            dpi: dpi_bucket(96.0 * zoom * scale),
            url_source: TileUrlSource::Blob,
            generation: (reader.tile_generation)(),
        };
        // Anti-loop: stop when the same viewport (no scroll/zoom/page change) exceeds the pass cap,
        // avoiding rasterize -> evict -> rasterize loops that freeze the main thread.
        const MAX_TILE_PASSES: u32 = 512;
        let key = (
            (scroll_left * 2.0) as i64,
            (scroll_top * 2.0) as i64,
            current,
            (zoom * 1000.0) as i64,
        );
        if tile_pass_key.get() != key {
            tile_pass_key.set(key);
            tile_passes.set(0);
        }
        // Hand only the current visible plan to the queue; `step` rasterizes wanted jobs
        // within a per-frame budget and drops jobs that went stale while scrolling.
        let jobs = plan_web_jobs(&ctx, &boxes);
        crate::web_tiles::set_plan(jobs, ctx.generation);
        if crate::web_tiles::step(ctx.generation) {
            let passes = tile_passes.get() + 1;
            tile_passes.set(passes);
            if passes <= MAX_TILE_PASSES {
                let mut reader = reader;
                reader.bump_tile_blobs();
            }
        } else {
            tile_passes.set(0);
        }
    });

    rsx! {
        div {
            class: "stage",
            if let Some(error) = error {
                div { class: "stage-card",
                    div { class: "stage-card-title", "这一页没能显示" }
                    div { class: "stage-card-message", "{error}" }
                    div { class: "stage-card-actions",
                        if let Some(retry) = on_retry {
                            button {
                                class: "stage-card-primary",
                                onclick: move |_| retry.call(()),
                                "重试"
                            }
                        }
                        button {
                            onclick: move |_| {
                                let mut reader = reader;
                                reader.error.set(None);
                            },
                            "关闭提示"
                        }
                    }
                }
            } else if let Some(message) = loading_message {
                // Document/fonts still loading: overlay + spinner, so no half-rendered page shows.
                div { class: "loading-overlay",
                    div { class: "loading-card",
                        div { class: "loading-spinner" }
                        div { class: "loading-text", "{message}" }
                    }
                }
            } else if loading && !tiles_on {
                div { class: "stage-message", "正在渲染…" }
            } else if continuous && count > 0 {
                div { class: "page-column",
                    for page_box in boxes.iter() {
                        {
                            let index = page_box.page;
                            let (width, height) = page_box.size;
                            let style = format!("width:{width:.1}px;height:{height:.1}px;");
                            let page_url = page_urls.get(index).cloned().flatten();
                            let page_image = web_page_image(index, page_box.mm);
                            let specs = match &tile_ctx {
                                Some(ctx) if measured && page_image.is_none() => page_tiles(
                                    ctx,
                                    index,
                                    page_box.mm,
                                    page_box.size,
                                    page_box.top,
                                    page_box.left,
                                ),
                                _ => Vec::new(),
                            };
                            let class = if tiles_on {
                                "page-wrap page-stack tiled"
                            } else if page_url.is_some() {
                                "page-wrap page-stack"
                            } else {
                                "page-placeholder"
                            };
                            rsx! {
                                div {
                                    key: "{index}",
                                    id: "ofd-page-{index}",
                                    class: "{class}",
                                    style: "{style}",
                                    onpointerdown: move |_| {
                                        let mut reader = reader;
                                        if (reader.current_page)() != index {
                                            reader.go_to(index);
                                        }
                                    },
                                    if let Some(url) = page_image {
                                        img {
                                            class: "page",
                                            src: "{url}",
                                            alt: "document page",
                                            draggable: "false",
                                        }
                                    } else if tiles_on {
                                        for spec in specs.iter() {
                                            img {
                                                key: "{spec.key}",
                                                class: "page-tile",
                                                src: "{spec.url}",
                                                style: spec.style(),
                                                alt: "",
                                                draggable: "false",
                                            }
                                        }
                                    } else if let Some(url) = page_url {
                                        img {
                                            class: "page",
                                            src: "{url}",
                                            alt: "document page",
                                            draggable: "false",
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else if count > 0 {
                div {
                    class: if tiles_on { "page-wrap tiled" } else { "page-wrap" },
                    style: "{page_style}",
                    onpointerdown: move |event| {
                        let point = event.data.element_coordinates();
                        let Some((x, y)) = to_page(point.x, point.y) else {
                            return;
                        };
                        let mut reader = reader;
                        if let Ok(Some(position)) = reader.hit_test(current, x, y) {
                            let state = Drag {
                                anchor: position,
                                focus: position,
                            };
                            drag.set(Some(state));
                            update_selection(state);
                        }
                    },
                    onpointermove: move |event| {
                        let Some(state) = drag() else {
                            return;
                        };
                        let point = event.data.element_coordinates();
                        let mut reader = reader;
                        let (width, height) = display;
                        // Drag outside the page bounds: turn to the adjacent page and keep selecting.
                        if (point.y < 0.0 || point.y > height) && width > 0.0 {
                            let index = (reader.current_page)();
                            let count = (reader.page_count)();
                            let target = if point.y < 0.0 {
                                index.checked_sub(1)
                            } else if index + 1 < count {
                                Some(index + 1)
                            } else {
                                None
                            };
                            if let Some(target) = target {
                                reader.go_to(target);
                                let (page_width, page_height) = (reader.page_size)();
                                let x = (point.x / width * page_width)
                                    .clamp(0.0, (page_width - 0.1).max(0.0));
                                let y = if point.y < 0.0 {
                                    (page_height - 1.0).max(0.0)
                                } else {
                                    0.0
                                };
                                if let Ok(Some(focus)) = reader.hit_test(target, x, y) {
                                    let next = Drag { focus, ..state };
                                    drag.set(Some(next));
                                    if let Ok(text) =
                                        reader.selection_text_between(next.anchor, next.focus)
                                    {
                                        reader.selected_text.set(Some(text));
                                    }
                                    if let Ok(pages) =
                                        reader.selection_rects_between(next.anchor, next.focus)
                                    {
                                        let rects = pages
                                            .into_iter()
                                            .find(|(page, _)| *page == target)
                                            .map(|(_, rects)| rects)
                                            .unwrap_or_default();
                                        reader.selection_rects.set(rects);
                                    }
                                }
                                return;
                            }
                        }
                        // Auto-scroll the container near the viewport edges.
                        if point.y < 24.0 || point.y > height - 24.0 {
                            let dy = if point.y < 24.0 { -80.0 } else { 80.0 };
                            spawn(async move {
                                let _ = document::eval(&format!(
                                    "const el = document.querySelector('.stage'); if (el) el.scrollTop += {dy};"
                                ))
                                .await;
                            });
                        }
                        let Some((x, y)) = to_page(point.x, point.y) else {
                            return;
                        };
                        let page = (reader.current_page)();
                        let Ok(Some(focus)) = reader.hit_test(page, x, y) else {
                            return;
                        };
                        let next = Drag { focus, ..state };
                        drag.set(Some(next));
                        update_selection(next);
                    },
                    onpointerup: move |_| drag.set(None),
                    onpointerleave: move |_| drag.set(None),
                    if let Some(url) = single_page_image {
                        img {
                            class: "page",
                            src: "{url}",
                            alt: "document page",
                            draggable: "false",
                        }
                    } else if tiles_on {
                        for spec in single_tiles.iter() {
                            img {
                                key: "{spec.key}",
                                class: "page-tile",
                                src: "{spec.url}",
                                style: spec.style(),
                                alt: "",
                                draggable: "false",
                            }
                        }
                    } else if let Some(url) = url {
                        img {
                            class: "page",
                            src: "{url}",
                            alt: "document page",
                            draggable: "false",
                        }
                    }
                    if !highlights.is_empty() && page_size.0 > 0.0 && page_size.1 > 0.0 {
                        div { class: "page-highlights",
                            for (index, rect) in highlights.iter().enumerate() {
                                {
                                    let left = rect.x / page_size.0 * 100.0;
                                    let top = rect.y / page_size.1 * 100.0;
                                    let width = rect.width / page_size.0 * 100.0;
                                    let height = rect.height / page_size.1 * 100.0;
                                    rsx! {
                                        div {
                                            key: "{index}",
                                            class: "page-highlight",
                                            style: "left:{left}%;top:{top}%;width:{width}%;height:{height}%;",
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else if empty {
                div { class: "stage-message", "打开一个 OFD、PDF 或 DOCX 文件开始阅读" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx<'a>(base: &'a str) -> TileContext<'a> {
        TileContext {
            scroll_left: 0.0,
            scroll_top: 0.0,
            client: (800.0, 600.0),
            dpr: 1.0,
            dpi: 96,
            url_source: TileUrlSource::Http(base),
            generation: 3,
        }
    }

    #[test]
    fn tiles_cover_the_visible_part_of_a_page() {
        // A4 at 96 DPI is 794x1123 device pixels; the viewport only shows the top-left 800x600.
        let tiles = page_tiles(
            &ctx("ofdbox://tile"),
            0,
            (210.0, 297.0),
            (794.0, 1123.0),
            0.0,
            0.0,
        );
        // 512 per column/row -> 2 columns x 2 rows (the prefetch margin pulls in the second row).
        assert_eq!(tiles.len(), 4, "{tiles:?}");
        assert_eq!(tiles[0].key, "0/96/0/0");
        assert_eq!(tiles[0].url, "ofdbox://tile/0/96/0/0.png?g=3");
        assert_eq!((tiles[0].left, tiles[0].top), (0.0, 0.0));
        assert_eq!((tiles[0].width, tiles[0].height), (512.0, 512.0));
        // The last column's tile touches the page's right edge; its width is the remainder.
        let last = tiles
            .iter()
            .find(|tile| tile.key == "0/96/1/0")
            .expect("second column");
        assert_eq!(last.left, 512.0);
        assert_eq!(last.width, 282.0);
    }

    #[test]
    fn offscreen_page_has_no_tiles() {
        let tiles = page_tiles(
            &ctx("ofdbox://tile"),
            0,
            (210.0, 297.0),
            (794.0, 1123.0),
            4000.0,
            0.0,
        );
        assert!(tiles.is_empty());
    }

    #[test]
    fn dpr_scales_tile_positions_and_urls() {
        let mut ctx = ctx("http://ofdbox.localhost/tile");
        ctx.dpr = 2.0;
        ctx.dpi = 192;
        let tiles = page_tiles(&ctx, 1, (210.0, 297.0), (794.0, 1123.0), 0.0, 0.0);
        let first = &tiles[0];
        assert_eq!(first.url, "http://ofdbox.localhost/tile/1/192/0/0.png?g=3");
        // Device pixels 512 / dpr 2 = 256 CSS px.
        assert_eq!((first.width, first.height), (256.0, 256.0));
        let second = tiles
            .iter()
            .find(|tile| tile.key == "1/192/1/0")
            .expect("second column");
        assert_eq!(second.left, 256.0);
    }

    #[test]
    fn scroll_limits_tiles_to_the_visible_band() {
        let mut ctx = ctx("ofdbox://tile");
        // Scroll near row 3 vertically: only the later rows should be included, not row 0.
        // Regression: the scroll offset used to be passed as (top, left), so vertical scrolling lost all tiles.
        ctx.scroll_top = 1024.0;
        let tiles = page_tiles(&ctx, 0, (210.0, 297.0), (794.0, 1123.0), 0.0, 0.0);
        assert!(tiles.iter().any(|tile| tile.key == "0/96/0/2"), "{tiles:?}");
        assert!(
            !tiles.iter().any(|tile| tile.key == "0/96/0/0"),
            "{tiles:?}"
        );
    }

    #[test]
    fn horizontal_scroll_past_the_page_has_no_tiles() {
        // After scrolling horizontally past the page (including the prefetch margin) no more tiles are fetched;
        let mut ctx = ctx("ofdbox://tile");
        ctx.scroll_left = 5000.0;
        ctx.scroll_top = 0.0;
        let tiles = page_tiles(&ctx, 0, (210.0, 297.0), (794.0, 1123.0), 0.0, 0.0);
        assert!(tiles.is_empty(), "{tiles:?}");
    }

    fn blob_ctx<'a>() -> TileContext<'a> {
        let mut ctx = ctx("ofdbox://blob");
        ctx.url_source = TileUrlSource::Blob;
        ctx
    }

    fn page_box(index: usize, top: f64, size: (f64, f64)) -> PageBox {
        PageBox {
            page: index,
            mm: (210.0, 297.0),
            size,
            top,
            left: 14.0,
        }
    }

    fn planned_pages(jobs: &[crate::web_tiles::Job]) -> Vec<u32> {
        jobs.iter()
            .filter_map(|job| match job {
                crate::web_tiles::Job::Page { page, .. } => Some(*page),
                crate::web_tiles::Job::Tile(_) => None,
            })
            .collect()
    }

    #[test]
    fn plan_skips_pages_outside_the_viewport() {
        // Eight A4 pages stacked at 1:1; only the first one touches the visible band.
        // Regression: planning every page made the web pipeline re-render and evict the same
        // page images forever, which froze the main thread on large documents.
        let boxes: Vec<PageBox> = (0..8)
            .map(|index| page_box(index, 14.0 + index as f64 * 1131.0, (794.0, 1123.0)))
            .collect();
        let pages = planned_pages(&plan_web_jobs(&blob_ctx(), &boxes));
        assert_eq!(pages, vec![0]);
    }

    #[test]
    fn plan_caps_whole_page_jobs_to_the_blob_cache() {
        // Eight small pages intersect the prefetch band; only the nearest ones fit in the
        // cache, so the farthest pages must not be planned at all.
        let boxes: Vec<PageBox> = (0..8)
            .map(|index| page_box(index, 14.0 + index as f64 * 100.0, (100.0, 100.0)))
            .collect();
        let pages = planned_pages(&plan_web_jobs(&blob_ctx(), &boxes));
        assert_eq!(pages.len(), crate::web_tiles::MAX_BLOB_PAGES, "{pages:?}");
        // The viewport center is near page 3, so the farthest pages (6, 7) are dropped.
        assert!(!pages.contains(&6) && !pages.contains(&7), "{pages:?}");
        assert!(pages.contains(&3), "{pages:?}");
    }
}
