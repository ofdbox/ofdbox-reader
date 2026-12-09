//! Benchmark: back-and-forth (zigzag) paging over one page range.
//!
//! Companion to `scroll_bench`: it opens the document once through [`ViewCore`],
//! then walks the same range forward and backward for several cycles, rendering
//! the visible viewport tiles through [`PagePreviewService`] on every visit and
//! printing the process working set. It answers whether revisiting pages that
//! were already parsed and rendered pushes the footprint up a second time.
//!
//! Usage:
//! `cargo run -q -p ofdbox-reader-view --features "wgpu27,render-service" --release \
//!      --example zigzag_bench -- <document> [last-page] [cycles] [dpi] [page-cache-mib]`

use std::sync::Arc;
use std::time::{Duration, Instant};

use ofdbox_folio::ir::{Group, Scene, Size};
use ofdbox_folio::render::{RenderPlan, WgpuContext, WgpuTarget};
use ofdbox_reader_core::{OpenHints, ReaderCacheOptions};
use ofdbox_reader_view::{
    PagePreviewService, PreviewEvent, PreviewFitRequest, PreviewPriority, TILE_PX, TileRequest,
    ViewCore, page_device_size, shared_image_budget, tile_range, tile_size,
};

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .expect("usage: <document> [last-page] [cycles] [dpi]");
    let last_page_arg = args.next().and_then(|value| value.parse::<usize>().ok());
    let cycles = args
        .next()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(4)
        .max(1);
    let dpi = args
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(144.0);
    let page_cache_mib = args
        .next()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(64);
    let viewport_width = 1200.0_f64;
    let viewport_height = 860.0_f64;

    let bytes = std::fs::read(&path).expect("read document");
    ofdbox_folio::reset_parse_stats();

    let open_started = Instant::now();
    let mut core = ViewCore::new();
    core.open_bytes_with_hints_and_cache(
        bytes,
        None,
        OpenHints::default(),
        ReaderCacheOptions {
            page_bytes: page_cache_mib * 1024 * 1024,
            image_bytes: 64 * 1024 * 1024,
        },
    )
    .expect("open document");
    core.set_viewport((viewport_width, viewport_height), 1.0);
    let open_ms = open_started.elapsed();

    let page_count = core.page_count();
    let last_page = last_page_arg
        .unwrap_or(page_count.saturating_sub(1))
        .min(page_count.saturating_sub(1));

    println!("document: {path}");
    println!(
        "pages: {page_count}, zigzag 0..={last_page} x {cycles} cycles at {dpi}dpi, \
         viewport {viewport_width}x{viewport_height}, page cache {page_cache_mib} MiB"
    );
    println!("open: {:.2} ms", open_ms.as_secs_f64() * 1000.0);

    let context = Arc::new(WgpuContext::new_blocking().expect("wgpu context"));
    let budget = shared_image_budget();
    let mut preview = PagePreviewService::new_with_shared_context_and_budget(
        Arc::clone(&context),
        budget.clone(),
    )
    .expect("preview service");
    let warmup_ok = warm_up_preview(&mut preview, &context);
    println!(
        "decoded-image budget: limit {:.1} MiB, warm-up {}\n",
        budget.limit() as f64 / (1024.0 * 1024.0),
        if warmup_ok { "ok" } else { "unavailable" }
    );

    let mut render_total = Duration::ZERO;
    let mut tiles_total = 0usize;
    let mut failures = 0usize;
    let mut peak_used = 0u64;
    let mut peak_rss = 0u64;
    let mut visits = 0usize;

    println!(
        "{:>5} {:>4} {:>5} {:>6} {:>10} {:>9} {:>9} {:>9}",
        "cycle", "leg", "page", "tiles", "render ms", "used MiB", "rss MiB", "parsed"
    );

    for cycle in 1..=cycles {
        for leg in 0..2 {
            let backward = leg == 1;
            let iterations: Vec<usize> = if backward {
                (0..=last_page).rev().collect()
            } else {
                (0..=last_page).collect()
            };
            let leg_started = Instant::now();
            let parsed_before = ofdbox_folio::parse_stats().pages_parsed;
            let mut leg_tiles = 0usize;
            let mut leg_visits = 0usize;

            for (index, &page) in iterations.iter().enumerate() {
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

                let render_started = Instant::now();
                // Ask the session for this page's plan: a revisit either hits the
                // session cache or shows up as another parse in the counters.
                let plan = core.page_plan(page).expect("page plan");

                let generation = (cycle * 2 + leg) as u64;
                let mut pending = 0usize;
                for (col, row, (width, height)) in &tiles {
                    let target = WgpuTarget::from_pixels(&context, *width, *height, dpi)
                        .expect("tile target");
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

                let deadline = Instant::now() + Duration::from_secs(30);
                while pending > 0 && Instant::now() < deadline {
                    match preview.poll() {
                        Some(PreviewEvent::Target { .. }) => pending -= 1,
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
                render_total += render_elapsed;
                tiles_total += tiles.len();
                leg_tiles += tiles.len();
                leg_visits += 1;
                visits += 1;

                // Prefetch the next page in this leg's direction while the current
                // page is still on screen: this is where a revisit either hits the
                // session cache or parses the page again.
                if let Some(&next) = iterations.get(index + 1) {
                    let _ = core.page_plan(next).expect("next page plan");
                }

                let used = budget.used();
                peak_used = peak_used.max(used);
                let rss = process_rss_bytes().unwrap_or(0);
                peak_rss = peak_rss.max(rss);

                if page % 10 == 0 || index + 1 == iterations.len() {
                    println!(
                        "{cycle:>5} {:>4} {page:>5} {:>6} {:>10.2} {:>9.2} {:>9.1} {:>9}",
                        if backward { "back" } else { "fwd" },
                        tiles.len(),
                        render_elapsed.as_secs_f64() * 1000.0,
                        used as f64 / (1024.0 * 1024.0),
                        rss as f64 / (1024.0 * 1024.0),
                        ofdbox_folio::parse_stats().pages_parsed - parsed_before,
                    );
                }
            }

            let parsed = ofdbox_folio::parse_stats().pages_parsed - parsed_before;
            println!(
                "leg {cycle}{}: {:>4} visits, {} tiles, {:.1} s, {} page parses, rss {:.1} MiB",
                if backward { "b" } else { "f" },
                leg_visits,
                leg_tiles,
                leg_started.elapsed().as_secs_f64(),
                parsed,
                process_rss_bytes().unwrap_or(0) as f64 / (1024.0 * 1024.0),
            );
        }
    }

    println!(
        "\ntotal: {:.1} s for {} tiles over {} page visits ({:.2} ms/visit, {:.2} ms/tile), \
         failures {}",
        render_total.as_secs_f64(),
        tiles_total,
        visits,
        render_total.as_secs_f64() * 1000.0 / visits.max(1) as f64,
        render_total.as_secs_f64() * 1000.0 / tiles_total.max(1) as f64,
        failures,
    );
    println!(
        "caches: peak decoded-image {:.1} MiB / {:.1} MiB, peak process RSS {:.1} MiB, \
         final RSS {:.1} MiB",
        peak_used as f64 / (1024.0 * 1024.0),
        budget.limit() as f64 / (1024.0 * 1024.0),
        peak_rss as f64 / (1024.0 * 1024.0),
        process_rss_bytes().unwrap_or(0) as f64 / (1024.0 * 1024.0),
    );
    let stats = ofdbox_folio::parse_stats();
    println!(
        "parse : documents {} (expect 1), pages parsed {} over {} visits (distinct {}), \
         snapshots {}",
        stats.documents_opened,
        stats.pages_parsed,
        visits,
        last_page + 1,
        stats.snapshots_parsed,
    );
}

fn poll_device(context: &WgpuContext) {
    let _ = context.device().poll(wgpu27::PollType::wait_indefinitely());
}

/// Current process working set in bytes, used to observe the whole session footprint.
#[cfg(windows)]
fn process_rss_bytes() -> Option<u64> {
    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut core::ffi::c_void,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    let mut counters = ProcessMemoryCounters {
        cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
        page_fault_count: 0,
        peak_working_set_size: 0,
        working_set_size: 0,
        quota_peak_paged_pool_usage: 0,
        quota_paged_pool_usage: 0,
        quota_peak_non_paged_pool_usage: 0,
        quota_non_paged_pool_usage: 0,
        pagefile_usage: 0,
        peak_pagefile_usage: 0,
    };
    // SAFETY: the counter struct matches PROCESS_MEMORY_COUNTERS and `cb` is its size.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    (ok != 0).then_some(counters.working_set_size as u64)
}

#[cfg(not(windows))]
fn process_rss_bytes() -> Option<u64> {
    None
}

/// Renders one tiny blank plan to pay the renderer's lazy device warm-up.
fn warm_up_preview(service: &mut PagePreviewService, context: &WgpuContext) -> bool {
    let scene = Scene {
        size: Size::new(1.0, 1.0),
        root: Group::default(),
        diagnostics: Vec::new(),
    };
    let plan = Arc::new(RenderPlan::from_scene(&scene));
    let Ok(target) = WgpuTarget::from_pixels(context, 8, 8, 96.0) else {
        return false;
    };
    let Ok(request) = service.request_fit_to_target(
        PreviewFitRequest {
            page: 0,
            width: 8,
            height: 8,
            priority: PreviewPriority::Low,
            generation: 0,
        },
        plan,
        Arc::new(target),
    ) else {
        return false;
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match service.poll() {
            Some(PreviewEvent::Target { request: id, .. }) if id == request => return true,
            Some(PreviewEvent::Error { request: id, .. }) if id == request => return false,
            Some(_) => {}
            None => std::hint::spin_loop(),
        }
    }
    false
}
