//! Render one page to PNG with the display core (wgpu backend, image pages fall back to CPU).
//!
//! ```text
//! cargo run -p ofdbox-reader-view --features wgpu --example render_frame_wgpu -- <input.ofd|pdf> <out.png> [zoom]
//! ```

use ofdbox_reader_view::{DisplayMode, TileSource, compose_png};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: render_frame_wgpu <input.ofd|pdf> <out.png> [zoom]");
        std::process::exit(2);
    }
    let input = &args[1];
    let output = &args[2];

    let bytes = std::fs::read(input)?;
    let mut source = TileSource::with_wgpu(96 * 1024 * 1024)?;
    source.open_bytes(bytes)?;
    let core = source.core_mut();
    core.set_viewport((1280.0, 900.0), 1.0);
    core.set_mode(DisplayMode::FitWidth);
    if let Some(zoom) = args.get(3).and_then(|value| value.parse::<f64>().ok()) {
        core.set_zoom(zoom);
    }
    let frame = source.plan_frame()?;
    let png = compose_png(&frame.plan, source.cache_mut())?;
    std::fs::write(output, png)?;
    println!(
        "wgpu render done: {} (backend={:?}, tiles={}, cache {:.1} MB)",
        output,
        source.backend(),
        frame.plan.tiles.len(),
        source.cache().bytes() as f64 / (1024.0 * 1024.0),
    );
    Ok(())
}
