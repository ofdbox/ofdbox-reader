//! Headless smoke check for `DisplayState`: drives a document through the display flows and
//! prints the frame plan statistics, without any UI toolkit.
//!
//! Usage: `cargo run -p ofdbox-reader-view --example display_smoke -- <document>`
//!
//! It is meant as a regression harness after refactors of the view/display split: the printed
//! tile counts, DPI buckets and dirty rects should stay stable for the same document and viewport.

use std::time::Instant;

use ofdbox_reader_view::{DisplayMode, DisplayState, ViewCore};

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: display_smoke <document>");
        std::process::exit(2);
    };
    let bytes = std::fs::read(&path).unwrap_or_else(|error| {
        eprintln!("read {path} failed: {error}");
        std::process::exit(2);
    });
    let mut core = ViewCore::new();
    let count = core.open_bytes(bytes).unwrap_or_else(|error| {
        eprintln!("open failed: {error}");
        std::process::exit(1);
    });
    println!("document: {path} ({count} pages)");

    // The UI thread owns the display state; the core keeps the session.
    let mut display = core.take_display();
    display.set_viewport((1200.0, 800.0), 1.0);
    println!(
        "viewport css {:?}, px {:?}, page 1/{} size {:?} mm",
        display.viewport_css(),
        display.viewport_px(),
        display.page_count(),
        display.page_sizes().first().copied().unwrap_or_default()
    );

    report("open/fit-width", &mut display);
    for mode in [
        DisplayMode::ActualSize,
        DisplayMode::FitWidth,
        DisplayMode::FitHeight,
        DisplayMode::FitPage,
    ] {
        display.set_mode(mode);
        report(&format!("mode {mode:?}"), &mut display);
    }

    display.set_mode(DisplayMode::FitWidth);
    display.set_zoom(2.0);
    report("zoom 200%", &mut display);

    let before = display.plan().dirty.len();
    display.scroll_by(0.0, 300.0);
    let plan = display.plan();
    println!(
        "scroll 300px: dirty {} -> {} rects, tiles {}, top placement y {}",
        before,
        plan.dirty.len(),
        plan.tiles.len(),
        plan.placements.first().map_or(0, |placement| placement.y)
    );

    display.set_continuous(true);
    display.set_mode(DisplayMode::FitPage);
    let plan = display.plan();
    let center_page = display.visible_page_at_center();
    display.note_visible_page(center_page);
    println!(
        "continuous fit-page: slots {}, tiles {}, visible page {} (of {})",
        plan.layout.slots.len(),
        plan.tiles.len(),
        display.current_page() + 1,
        display.page_count()
    );

    // A few plan calls should be cheap: no layout rebuild when nothing changed.
    let started = Instant::now();
    let mut total = 0usize;
    for _ in 0..100 {
        total += display.plan().placements.len();
    }
    let elapsed = started.elapsed();
    println!(
        "100 plans: {:?} total ({:.2} ms each), average placements {}",
        elapsed,
        elapsed.as_secs_f64() * 10.0,
        total / 100
    );
}

fn report(label: &str, display: &mut DisplayState) {
    let plan = display.plan();
    let pages: std::collections::BTreeSet<u32> = plan.tiles.iter().map(|key| key.page).collect();
    println!(
        "{label:>18}: zoom {:.3} dpi {:>3} tiles {:>3} placements {:>3} pages {:?} dirty {} overlays {}",
        display.zoom(),
        plan.dpi,
        plan.tiles.len(),
        plan.placements.len(),
        pages,
        plan.dirty.len(),
        plan.overlays.len()
    );
}
