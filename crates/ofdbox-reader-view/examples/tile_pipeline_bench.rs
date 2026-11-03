//! Benchmark: direct tile rendering vs pipeline-rendered targets.
//!
//! Both paths render the same visible tiles of one page on the same wgpu device:
//! - direct: `WgpuBackend::render_region` called on the caller thread (what the viewport does today);
//! - pipeline: tiles are queued to folio's `PipelineService` with a shared context and rendered on
//!   its worker thread into caller-provided `WgpuTarget`s.
//!
//! Usage:
//! `cargo run -q -p ofdbox-reader-view --features "wgpu27,render-service" --release \
//!      --example tile_pipeline_bench -- <document> [page] [dpi] [viewport-w] [viewport-h]`

use std::sync::Arc;
use std::time::{Duration, Instant};

use ofdbox_folio::render::{RenderPlan, WgpuBackend, WgpuContext, WgpuTarget};
use ofdbox_reader_view::{PagePreviewService, PreviewEvent, PreviewPriority, TileRequest};
use ofdbox_reader_view::{TILE_PX, ViewCore, page_device_size, tile_range, tile_size};

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: <document> [page] [dpi] [w] [h]");
    let page = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let dpi = args
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(144.0);
    let viewport_width = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1200.0);
    let viewport_height = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(860.0);

    let bytes = std::fs::read(&path).expect("read document");
    let mut core = ViewCore::new();
    core.open_bytes(bytes).expect("open document");
    core.set_viewport((viewport_width, viewport_height), 1.0);
    core.set_current_page(page);
    let scene = core.scene(page).expect("page scene");
    let page_mm = core.page_sizes()[page];
    let page_device = page_device_size(page_mm, dpi);
    let visible = (
        0,
        0,
        page_device.0.min(viewport_width as u32),
        page_device.1.min(viewport_height as u32),
    );
    let Some((col0, col1, row0, row1)) = tile_range(page_device, visible) else {
        println!("no visible tiles");
        return;
    };
    let mut tiles = Vec::new();
    for row in row0..=row1 {
        for col in col0..=col1 {
            tiles.push((col, row, tile_size(page_device, col, row)));
        }
    }
    let count = tiles.len();
    println!(
        "document: {path}\npage: {page} {:.0}x{:.0}mm -> {}x{}px @ {dpi}dpi, viewport {viewport_width}x{viewport_height}, {count} tiles\n",
        page_mm.0, page_mm.1, page_device.0, page_device.1
    );

    let context = Arc::new(WgpuContext::new_blocking().expect("wgpu context"));
    let backend = WgpuBackend::from_shared(Arc::clone(&context)).expect("wgpu backend");

    // ---- direct path -------------------------------------------------------
    let mut direct_time = Duration::ZERO;
    let mut direct_renders = 0usize;
    for (col, row, (width, height)) in &tiles {
        let target =
            WgpuTarget::from_pixels(&context, *width, *height, dpi).expect("direct target");
        let origin = ((*col * TILE_PX) as f64, (*row * TILE_PX) as f64);
        let started = Instant::now();
        backend
            .render_region(&scene, &target, origin)
            .expect("direct render");
        direct_time += started.elapsed();
        direct_renders += 1;
    }
    let poll_started = Instant::now();
    context
        .device()
        .poll(wgpu27::PollType::wait_indefinitely())
        .expect("poll device");
    let direct_gpu_wait = poll_started.elapsed();
    println!(
        "direct : submit {:.2} ms ({} tiles, {:.2} ms/tile), device wait {:.2} ms, total {:.2} ms",
        direct_time.as_secs_f64() * 1000.0,
        direct_renders,
        direct_time.as_secs_f64() * 1000.0 / direct_renders as f64,
        direct_gpu_wait.as_secs_f64() * 1000.0,
        (direct_time + direct_gpu_wait).as_secs_f64() * 1000.0,
    );

    // warm pass (scene/device plan/path caches already populated)
    let mut warm_direct = Duration::ZERO;
    for (col, row, (width, height)) in &tiles {
        let target =
            WgpuTarget::from_pixels(&context, *width, *height, dpi).expect("direct target");
        let origin = ((*col * TILE_PX) as f64, (*row * TILE_PX) as f64);
        let started = Instant::now();
        backend
            .render_region(&scene, &target, origin)
            .expect("warm direct render");
        warm_direct += started.elapsed();
    }
    println!(
        "direct : warm {:.2} ms ({} tiles, {:.2} ms/tile)",
        warm_direct.as_secs_f64() * 1000.0,
        count,
        warm_direct.as_secs_f64() * 1000.0 / count as f64,
    );

    // ---- direct path with a prebuilt plan (no per-tile scene fingerprint) ----
    let plan_started = Instant::now();
    let plan = Arc::new(RenderPlan::from_scene(&scene));
    let plan_time = plan_started.elapsed();
    let mut prepared_time = Duration::ZERO;
    for (col, row, (width, height)) in &tiles {
        let target =
            WgpuTarget::from_pixels(&context, *width, *height, dpi).expect("direct target");
        let origin = ((*col * TILE_PX) as f64, (*row * TILE_PX) as f64);
        let started = Instant::now();
        backend
            .render_plan_region(Arc::clone(&plan), &target, origin)
            .expect("prepared direct render");
        prepared_time += started.elapsed();
    }
    println!(
        "direct : plan build {:.2} ms; prepared-plan cold {:.2} ms ({} tiles, {:.2} ms/tile)",
        plan_time.as_secs_f64() * 1000.0,
        prepared_time.as_secs_f64() * 1000.0,
        count,
        prepared_time.as_secs_f64() * 1000.0 / count as f64,
    );
    let mut prepared_warm = Duration::ZERO;
    for (col, row, (width, height)) in &tiles {
        let target =
            WgpuTarget::from_pixels(&context, *width, *height, dpi).expect("direct target");
        let origin = ((*col * TILE_PX) as f64, (*row * TILE_PX) as f64);
        let started = Instant::now();
        backend
            .render_plan_region(Arc::clone(&plan), &target, origin)
            .expect("prepared direct render");
        prepared_warm += started.elapsed();
    }
    println!(
        "direct : prepared-plan warm {:.2} ms ({} tiles, {:.2} ms/tile)",
        prepared_warm.as_secs_f64() * 1000.0,
        count,
        prepared_warm.as_secs_f64() * 1000.0 / count as f64,
    );

    // ---- plan scheduler path -------------------------------------------------
    let mut preview =
        PagePreviewService::new_with_shared_context(Arc::clone(&context)).expect("preview service");
    let cold = std::env::args().any(|value| value == "--cold");
    if !cold {
        let mut warm = 0usize;
        for (col, row, (width, height)) in &tiles {
            let target =
                WgpuTarget::from_pixels(&context, *width, *height, dpi).expect("warm target");
            preview
                .request_tile(
                    TileRequest {
                        page,
                        width: *width,
                        height: *height,
                        dpi,
                        origin_px: ((*col * TILE_PX) as f64, (*row * TILE_PX) as f64),
                        priority: PreviewPriority::High,
                        generation: 1,
                    },
                    Arc::clone(&plan),
                    Arc::new(target),
                )
                .expect("queue warm tile");
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while warm < count && Instant::now() < deadline {
            match preview.poll() {
                Some(PreviewEvent::Target { .. }) => warm += 1,
                Some(PreviewEvent::Error { .. }) => warm += 1,
                _ => std::hint::spin_loop(),
            }
        }
    }

    let mut requests = Vec::new();
    let queue_started = Instant::now();
    for (col, row, (width, height)) in &tiles {
        let target =
            WgpuTarget::from_pixels(&context, *width, *height, dpi).expect("pipeline target");
        let id = preview
            .request_tile(
                TileRequest {
                    page,
                    width: *width,
                    height: *height,
                    dpi,
                    origin_px: ((*col * TILE_PX) as f64, (*row * TILE_PX) as f64),
                    priority: PreviewPriority::High,
                    generation: 1,
                },
                Arc::clone(&plan),
                Arc::new(target),
            )
            .expect("queue tile");
        requests.push(id);
    }
    let queue_time = queue_started.elapsed();

    let mut target_at = std::collections::HashMap::new();
    let mut errors = 0usize;
    let deadline = Instant::now() + Duration::from_secs(20);
    while target_at.len() + errors < count && Instant::now() < deadline {
        match preview.poll() {
            Some(PreviewEvent::Target { request, .. }) => {
                target_at
                    .entry(request)
                    .or_insert_with(|| queue_started.elapsed());
            }
            Some(PreviewEvent::Error { message, .. }) => {
                errors += 1;
                eprintln!("pipeline tile failed: {message}");
            }
            Some(_) => {}
            None => std::hint::spin_loop(),
        }
    }
    let wait_time = queue_started.elapsed();
    let mut done_ms = target_at
        .values()
        .map(|value| value.as_secs_f64() * 1000.0)
        .collect::<Vec<_>>();
    done_ms.sort_by(f64::total_cmp);
    println!(
        "plan   : queue {:.2} ms, first tile {:.2} ms, all {:.2} ms ({} ok, {} failed)",
        queue_time.as_secs_f64() * 1000.0,
        done_ms.first().copied().unwrap_or(f64::NAN),
        wait_time.as_secs_f64() * 1000.0,
        target_at.len(),
        errors,
    );
}
