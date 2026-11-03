//! Benchmark: multi-page scroll and prefetch with the reader's plan pipeline.
//!
//! Opens a document once through [`ViewCore`] (one `ReaderSession`, one parsed
//! `Document`), then walks pages in reading order. For every page it renders the
//! visible viewport tiles through [`PagePreviewService`] while prefetching the
//! next page's plan, printing a per-page timing and decoded-image memory curve.
//!
//! The report proves two things:
//! - the document is opened once and each page is parsed once, then served from
//!   the session caches (`ofdbox_folio::parse_stats()`);
//! - every renderer (preview service and viewport rasterizer) charges its decoded
//!   images to one process-wide `CacheBudget`, so the decoded-image footprint
//!   stays under a single limit while scrolling.
//!
//! Usage:
//! `cargo run -q -p ofdbox-reader-view --features "wgpu27,render-service" --release \
//!      --example scroll_bench -- <document> [first-page] [page-count] [dpi] [viewport-w] [viewport-h]`

use std::sync::Arc;
use std::time::{Duration, Instant};

use ofdbox_folio::render::{WgpuContext, WgpuTarget};
use ofdbox_reader_view::{
    PagePreviewService, PreviewEvent, PreviewPriority, TILE_PX, TileRequest, ViewCore,
    page_device_size, shared_image_budget, tile_range, tile_size,
};

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .expect("usage: <document> [first-page] [page-count] [dpi] [viewport-w] [viewport-h]");
    let first_page = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0usize);
    let requested_pages = args.next().and_then(|value| value.parse().ok());
    let dpi = args
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(144.0);
    let viewport_width = args
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(1200.0);
    let viewport_height = args
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(860.0);

    let bytes = std::fs::read(&path).expect("read document");
    ofdbox_folio::reset_parse_stats();

    let mut core = ViewCore::new();
    core.open_bytes(bytes).expect("open document");
    core.set_viewport((viewport_width, viewport_height), 1.0);
    let page_count = core.page_count();
    let first_page = first_page.min(page_count.saturating_sub(1));
    let pages = requested_pages
        .unwrap_or(12)
        .clamp(1, page_count.saturating_sub(first_page));
    let last_page = (first_page + pages - 1).min(page_count.saturating_sub(1));
    println!(
        "document: {path}\npages: {page_count}, scrolling pages {first_page}..={last_page} \
         at {dpi}dpi, viewport {viewport_width}x{viewport_height}",
    );

    let context = Arc::new(WgpuContext::new_blocking().expect("wgpu context"));
    let budget = shared_image_budget();
    let mut preview = PagePreviewService::new_with_shared_context_and_budget(
        Arc::clone(&context),
        budget.clone(),
    )
    .expect("preview service");
    println!(
        "decoded-image budget: limit {:.1} MiB, shared by every reader renderer",
        budget.limit() as f64 / (1024.0 * 1024.0)
    );
    // With prefetch the next page is read while the current page is shown (the desktop
    // worker's idle prefetcher); `--cold` builds the plan right before rendering instead.
    let cold = std::env::args().any(|value| value == "--cold");
    println!(
        "page parse: {}\n",
        if cold {
            "on the scroll path (cold, no prefetch)"
        } else {
            "hidden by prefetch (warm)"
        }
    );

    println!(
        "{:>4} {:>5} {:>10} {:>13} {:>11} {:>10}",
        "page", "tiles", "render ms", "first tile ms", "prefetch ms", "used MiB"
    );

    let mut initial_parse = Duration::ZERO;
    let mut current_plan = if cold {
        None
    } else {
        let plan_started = Instant::now();
        let plan = core.page_plan(first_page).expect("page plan");
        initial_parse = plan_started.elapsed();
        Some(plan)
    };
    let mut total_render = Duration::ZERO;
    let mut total_prefetch = Duration::ZERO;
    let mut total_tiles = 0usize;
    let mut peak_used = 0u64;
    let mut failures = 0usize;

    for page in first_page..=last_page {
        let page_mm = core.page_sizes()[page];
        let page_device = page_device_size(page_mm, dpi);
        let visible = (
            0,
            0,
            page_device.0.min(viewport_width.max(1.0) as u32),
            page_device.1.min(viewport_height.max(1.0) as u32),
        );
        let mut tiles = Vec::new();
        if let Some((col0, col1, row0, row1)) = tile_range(page_device, visible) {
            for row in row0..=row1 {
                for col in col0..=col1 {
                    tiles.push((col, row, tile_size(page_device, col, row)));
                }
            }
        }

        let generation = page as u64 + 1;
        let render_started = Instant::now();
        if current_plan.is_none() {
            current_plan = Some(core.page_plan(page).expect("page plan"));
        }
        let plan = Arc::clone(current_plan.as_ref().expect("current page plan"));
        let mut pending = 0usize;
        for (col, row, (width, height)) in &tiles {
            let target =
                WgpuTarget::from_pixels(&context, *width, *height, dpi).expect("tile target");
            preview
                .request_tile(
                    TileRequest {
                        page,
                        width: *width,
                        height: *height,
                        dpi,
                        origin_px: ((*col * TILE_PX) as f64, (*row * TILE_PX) as f64),
                        priority: PreviewPriority::High,
                        generation,
                    },
                    Arc::clone(&plan),
                    Arc::new(target),
                )
                .expect("queue tile");
            pending += 1;
        }
        let mut first_tile = None;
        let deadline = Instant::now() + Duration::from_secs(30);
        while pending > 0 && Instant::now() < deadline {
            match preview.poll() {
                Some(PreviewEvent::Target { .. }) => {
                    first_tile.get_or_insert_with(|| render_started.elapsed());
                    pending -= 1;
                }
                Some(PreviewEvent::Error { message, .. }) => {
                    failures += 1;
                    pending = pending.saturating_sub(1);
                    eprintln!("page {page}: tile failed: {message}");
                }
                Some(_) => {}
                None => std::hint::spin_loop(),
            }
        }
        poll_device(&context);
        let render_elapsed = render_started.elapsed();
        total_render += render_elapsed;
        total_tiles += tiles.len();

        let mut prefetch = Duration::ZERO;
        if cold {
            current_plan = None;
        } else if page < last_page {
            let prefetch_started = Instant::now();
            current_plan = Some(core.page_plan(page + 1).expect("next page plan"));
            prefetch = prefetch_started.elapsed();
            total_prefetch += prefetch;
        }
        let used = budget.used();
        peak_used = peak_used.max(used);
        println!(
            "{page:>4} {:>5} {:>10.2} {:>13.2} {:>11.2} {:>10.2}",
            tiles.len(),
            render_elapsed.as_secs_f64() * 1000.0,
            first_tile.map_or(f64::NAN, |value| value.as_secs_f64() * 1000.0),
            prefetch.as_secs_f64() * 1000.0,
            used as f64 / (1024.0 * 1024.0),
        );
    }

    // Revisiting the first page must reuse the parsed plan instead of parsing it again.
    let before_revisit = ofdbox_folio::parse_stats();
    let _ = core.page_plan(first_page).expect("revisit plan");
    let after_revisit = ofdbox_folio::parse_stats();
    let revisit_parsed = after_revisit.pages_parsed - before_revisit.pages_parsed;
    let visits = (last_page - first_page + 1) as u64;

    println!(
        "\ntotal: {:.2} ms for {} tiles over {} pages ({:.2} ms/page, {:.2} ms/tile), \
         prefetch {:.2} ms, failures {}",
        total_render.as_secs_f64() * 1000.0,
        total_tiles,
        visits,
        total_render.as_secs_f64() * 1000.0 / visits as f64,
        total_render.as_secs_f64() * 1000.0 / total_tiles.max(1) as f64,
        total_prefetch.as_secs_f64() * 1000.0,
        failures,
    );
    println!(
        "caches: peak decoded-image use {:.1} MiB / {:.1} MiB, initial plan {:.2} ms",
        peak_used as f64 / (1024.0 * 1024.0),
        budget.limit() as f64 / (1024.0 * 1024.0),
        initial_parse.as_secs_f64() * 1000.0,
    );
    println!(
        "parse : documents {} (expect 1), pages {} (expect {}), snapshots {}, revisit parsed {} (expect 0)",
        after_revisit.documents_opened,
        after_revisit.pages_parsed,
        visits,
        after_revisit.snapshots_parsed,
        revisit_parsed,
    );
    if after_revisit.documents_opened == 1
        && after_revisit.pages_parsed == visits
        && revisit_parsed == 0
    {
        println!("=> single document open and single parse per page: ok");
    } else {
        println!("=> unexpected parse pattern: investigate");
    }
}

fn poll_device(context: &WgpuContext) {
    let _ = context.device().poll(wgpu27::PollType::wait_indefinitely());
}
