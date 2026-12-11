//! Times one tile at several zoom levels, to see whether a tile costs more when zoomed in.
//!
//! ```text
//! cargo run -p ofdbox-reader-view --example tile-cost -- <document> [page]
//! ```
//!
//! A tile covers a fixed 512x512 device pixels, so if the renderer only touches the requested
//! region the cost should be roughly flat across DPI. A cost that grows with the DPI means the
//! whole page is prepared (or rasterized) for every tile.

use std::time::Instant;

use ofdbox_reader_view::TileSource;
use ofdbox_reader_view::tiles::TileKey;

const TILE_PX: u32 = 512;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("usage: tile-cost <document> [page]");
        std::process::exit(2);
    };
    let page: usize = args.next().and_then(|value| value.parse().ok()).unwrap_or(0);
    let bytes = std::fs::read(&path).unwrap_or_else(|error| {
        eprintln!("cannot read {path}: {error}");
        std::process::exit(2);
    });

    let mut source = TileSource::new(64 * 1024 * 1024);
    let count = source
        .open_bytes(bytes)
        .unwrap_or_else(|error| {
            eprintln!("cannot open: {error}");
            std::process::exit(2);
        });
    let sizes = source.core().page_sizes().to_vec();
    let (width_mm, height_mm) = sizes.get(page).copied().unwrap_or((210.0, 297.0));
    println!("{path}: {count} pages, page {page} is {width_mm:.0}x{height_mm:.0} mm");

    for dpi in [96_u32, 192, 384, 768, 1536, 3072] {
        // Tiles that fit the screen at this DPI, to price a whole viewport as well.
        let device_w = (width_mm * f64::from(dpi) / 25.4).ceil() as u32;
        let device_h = (height_mm * f64::from(dpi) / 25.4).ceil() as u32;
        let cols = device_w.div_ceil(TILE_PX);
        let rows = device_h.div_ceil(TILE_PX);

        // One tile, warmed (second render hits the page cache).
        let key = TileKey::new(page, dpi, 0, 0);
        let generation = source.core().generation();
        let started = Instant::now();
        let _ = source.tile_rgba(key, generation);
        let cold = started.elapsed();

        let started = Instant::now();
        let _ = source.tile_rgba(key, generation);
        let warm = started.elapsed();

        // Price the tiles that a phone viewport (about 400x900 CSS px at 2.6 dpr) shows.
        let visible_cols = 3_u32;
        let visible_rows = 5_u32;
        let started = Instant::now();
        let mut rendered = 0;
        for row in 0..visible_rows.min(rows) {
            for col in 0..visible_cols.min(cols) {
                let key = TileKey::new(page, dpi, col, row);
                if source.tile_rgba(key, generation).is_ok() {
                    rendered += 1;
                }
            }
        }
        let screen = started.elapsed();
        println!(
            "dpi {dpi:>3}: page {cols}x{rows} tiles | one tile cold {:>7.1} ms, warm {:>7.1} ms | {rendered} tiles {:>8.1} ms ({:.0} ms/tile)",
            cold.as_secs_f64() * 1000.0,
            warm.as_secs_f64() * 1000.0,
            screen.as_secs_f64() * 1000.0,
            screen.as_secs_f64() * 1000.0 / f64::from(rendered.max(1)),
        );
    }
}
