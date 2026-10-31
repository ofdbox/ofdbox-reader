//! Render one page to PNG with the display core (CPU backend).
//!
//! ```text
//! cargo run -p ofdbox-reader-view --example render_frame -- <input.ofd|pdf> <out.png> [zoom] [width] [height]
//! ```

use ofdbox_reader_view::{DisplayMode, TileSource, compose_png};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: render_frame <input.ofd|pdf> <out.png> [zoom] [width] [height]");
        std::process::exit(2);
    }
    let input = &args[1];
    let output = &args[2];
    let zoom = args.get(3).and_then(|value| value.parse::<f64>().ok());
    let width = args
        .get(4)
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(1280.0);
    let height = args
        .get(5)
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(900.0);

    let bytes = std::fs::read(input)?;
    let mut source = TileSource::new(96 * 1024 * 1024);
    let pages = source.open_bytes(bytes)?;
    let core = source.core_mut();
    core.set_viewport((width, height), 1.0);
    core.set_mode(DisplayMode::FitWidth);
    if let Some(zoom) = zoom {
        core.set_zoom(zoom);
    }
    let frame = source.plan_frame()?;
    let png = compose_png(&frame.plan, source.cache_mut())?;
    std::fs::write(output, png)?;
    println!(
        "rendered page {} of {pages}: {} (zoom={:.2}, tiles={}, dirty={}, cache {:.1} MB)",
        source.core().current_page() + 1,
        output,
        source.core().zoom(),
        frame.plan.tiles.len(),
        frame.plan.dirty.len(),
        source.cache().bytes() as f64 / (1024.0 * 1024.0),
    );
    Ok(())
}
