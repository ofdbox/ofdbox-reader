//! Render one page of a document to PNG for visual regression checks.
//!
//! ```text
//! cargo run -p ofdbox-reader-view --example repro_page -- <input> <out.png> <page> [zoom] [cpu|gpu] [compact: 0..3]
//! cargo run -p ofdbox-reader-view --features wgpu30 --example repro_page -- ... gpu ...
//! ```

use ofdbox_folio::ir::CompactLevel;
use ofdbox_reader_view::{DisplayMode, OpenHints, SourceFormat, TileSource, compose_png};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: repro_page <input> <out.png> <page> [zoom] [cpu|gpu] [compact: 0..3]");
        std::process::exit(2);
    }
    let input = &args[1];
    let output = &args[2];
    let page: usize = args[3].parse().unwrap_or(0);
    let zoom = args.get(4).and_then(|value| value.parse::<f64>().ok());
    let backend = args.get(5).map(String::as_str).unwrap_or("cpu");
    let compact: u8 = args
        .get(6)
        .and_then(|value| value.parse().ok())
        .unwrap_or(1);
    let dpr: f32 = args
        .get(7)
        .and_then(|value| value.parse().ok())
        .unwrap_or(1.0);

    let bytes = std::fs::read(input)?;
    let mut source = match backend {
        "gpu" => {
            #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
            {
                TileSource::with_wgpu(256 * 1024 * 1024)?
            }
            #[cfg(not(any(feature = "wgpu27", feature = "wgpu30")))]
            {
                eprintln!("gpu backend needs --features wgpu30");
                std::process::exit(2);
            }
        }
        _ => TileSource::new(256 * 1024 * 1024),
    };
    let extension = std::path::Path::new(input)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let hints = if extension == "md" || extension == "markdown" {
        OpenHints {
            format: Some(SourceFormat::Markdown),
            base_dir: std::path::Path::new(input)
                .parent()
                .map(std::path::Path::to_path_buf),
        }
    } else {
        OpenHints::default()
    };
    source.open_bytes_with_hints(bytes, hints)?;
    let core = source.core_mut();
    core.set_compact_level(match compact {
        0 => CompactLevel::Off,
        2 => CompactLevel::Balanced,
        3 => CompactLevel::Aggressive,
        _ => CompactLevel::Safe,
    });
    core.set_viewport((1400.0, 900.0), dpr);
    core.set_mode(DisplayMode::FitWidth);
    core.set_current_page(page);
    if let Some(zoom) = zoom {
        core.set_zoom(zoom);
    }
    let frame = source.plan_frame()?;
    let png = compose_png(&frame.plan, source.cache_mut())?;
    std::fs::write(output, png)?;
    println!(
        "page {} backend={:?} compact={compact} zoom={:.2} dpi={:.0} -> {output}",
        page + 1,
        source.backend(),
        source.core().zoom(),
        frame.plan.dpi,
    );
    Ok(())
}
