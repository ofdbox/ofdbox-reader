//! Debug helper: request one whole-page preview and print the first event.

use std::time::{Duration, Instant};

use ofdbox_reader_view::{
    PagePreviewService, PreviewEvent, PreviewPriority, PreviewRequest, ViewCore,
};

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: preview_test <document>");
        return;
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            println!("read failed: {error}");
            return;
        }
    };
    let mut core = ViewCore::new();
    if let Err(error) = core.open_bytes(bytes) {
        println!("open failed: {error}");
        return;
    }
    let plan = match core.session_mut().page_plan(0) {
        Ok(plan) => plan,
        Err(error) => {
            println!("page plan failed: {error}");
            return;
        }
    };
    let mut service = match PagePreviewService::new() {
        Ok(service) => service,
        Err(error) => {
            println!("preview service failed: {error}");
            return;
        }
    };
    let request = PreviewRequest {
        page: 0,
        width: 529,
        height: 748,
        dpi: 64.0,
        origin_px: (0.0, 0.0),
        priority: PreviewPriority::High,
        generation: 1,
    };
    match service.request(request, plan) {
        Ok(id) => println!("queued request {id}"),
        Err(error) => {
            println!("request failed: {error}");
            return;
        }
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        match service.poll() {
            Some(PreviewEvent::Frame {
                request,
                generation,
                page,
                width,
                height,
                rgba,
            }) => {
                println!(
                    "frame request {request} gen {generation} page {page} {width}x{height} bytes {}",
                    rgba.len()
                );
                return;
            }
            #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
            Some(PreviewEvent::Target {
                request,
                generation,
                page,
                width,
                height,
                ..
            }) => {
                println!("target request {request} gen {generation} page {page} {width}x{height}");
                return;
            }
            Some(PreviewEvent::Error {
                request, message, ..
            }) => {
                println!("request {request} failed: {message}");
                return;
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    println!("timeout waiting for preview");
}
