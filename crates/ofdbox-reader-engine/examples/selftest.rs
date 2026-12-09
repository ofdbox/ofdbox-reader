// Integration self-test for the native engine port.
//
//   cargo run -p ofdbox-reader-engine --example selftest -- <document>
//
// Opens the document on the engine thread, prints its metadata and renders one tile plus one
// thumbnail, so the shell's blank-page problems can be narrowed down to the engine or to the
// transport.

use std::path::Path;
use std::time::Instant;

use ofdbox_reader_engine::EngineHandle;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: selftest <document>")?;
    let fonts = [
        (
            "ofdbox-hei-gb2312.ttf",
            "../../ui/public/fonts/ofdbox-hei-gb2312.ttf",
        ),
        (
            "ofdbox-kai-gb2312.ttf",
            "../../ui/public/fonts/ofdbox-kai-gb2312.ttf",
        ),
        (
            "ofdbox-song-gb2312.ttf",
            "../../ui/public/fonts/ofdbox-song-gb2312.ttf",
        ),
    ];

    let engine = EngineHandle::spawn(None);
    engine.set_fonts(
        fonts
            .iter()
            .map(|(name, font_path)| {
                (
                    (*name).to_owned(),
                    std::fs::read(font_path).unwrap_or_default(),
                )
            })
            .collect(),
    );

    let started = Instant::now();
    let backend = std::env::args().nth(2).unwrap_or_else(|| "cpu".to_owned());
    engine.set_backend(&backend)?;
    println!("requested backend: {backend}");
    let info = engine.open_path(Path::new(&path), None)?;
    let open_ms = started.elapsed().as_secs_f64() * 1000.0;
    println!("engine render options: {:?}", engine.render_options());
    println!(
        "open: {} pages={} page0={:?} missing_fonts={} outline={} ({open_ms:.1} ms)",
        info.name,
        info.page_count,
        info.page_sizes_mm.first(),
        info.has_missing_fonts,
        info.outline.len()
    );
    // The UI consumes this JSON; print it so the field names are checked, not assumed.
    println!("docinfo: {}", serde_json::to_string(&info)?);

    let generation = engine.generation();
    let started = Instant::now();
    let tile = engine.tile_png(0, 96, 0, 0, generation)?;
    let tile_ms = started.elapsed().as_secs_f64() * 1000.0;
    match &tile {
        Some(png) => println!(
            "tile: {} bytes, png={} ({tile_ms:.1} ms)",
            png.len(),
            is_png(png)
        ),
        None => println!("tile: None (stale generation or out of range)"),
    }

    // Second-page tiles at three DPIs: the first tile pays scene build, the rest are steady state.
    for dpi in [96u32, 144, 192] {
        let generation = engine.generation();
        let started = Instant::now();
        let mut bytes = 0;
        let mut count = 0;
        for col in 0..3u32 {
            for row in 0..3u32 {
                if let Some(png) = engine.tile_png(1, dpi, col, row, generation)? {
                    bytes += png.len();
                    count += 1;
                }
            }
        }
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        println!(
            "dpi={dpi:>3} png tiles={count} bytes={bytes} total={elapsed:.1} ms per-tile={:.1} ms",
            elapsed / count.max(1) as f64
        );
    }

    // Cold comparison: each pass changes the compaction level, which clears the tile cache.
    for (label, level) in [("rgba", CompactLevel::Off), ("png", CompactLevel::Safe)] {
        engine.set_compact_level(level);
        let generation = engine.generation();
        let started = Instant::now();
        let mut bytes = 0;
        let mut count = 0;
        for col in 0..3u32 {
            for row in 0..3u32 {
                if label == "rgba" {
                    if let Some(tile) = engine.tile_rgba(1, 96, col, row, generation)? {
                        bytes += tile.data.len();
                        count += 1;
                    }
                } else if let Some(png) = engine.tile_png(1, 96, col, row, generation)? {
                    bytes += png.len();
                    count += 1;
                }
            }
        }
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        println!(
            "cold {label:>4} dpi=96 tiles={count} bytes={bytes} total={elapsed:.1} ms per-tile={:.1} ms",
            elapsed / count.max(1) as f64
        );
    }

    let thumb = engine.thumbnail_png(0, 200)?;
    println!("thumbnail: {} bytes, png={}", thumb.len(), is_png(&thumb));

    // The panel asks for a screenful of thumbnails right after opening; a failure here is what
    // leaves the grid empty.
    for page in 0..8 {
        let started = Instant::now();
        match engine.thumbnail_png(page, 240) {
            Ok(png) => println!(
                "thumb page={page} bytes={} png={} ({:.1} ms)",
                png.len(),
                is_png(&png),
                started.elapsed().as_secs_f64() * 1000.0
            ),
            Err(error) => println!("thumb page={page} failed: {error}"),
        }
    }

    // Compaction presets: the generation bumps and the rasterized bytes change per level.
    use ofdbox_reader_view::CompactLevel;
    for (name, level) in [
        ("off", CompactLevel::Off),
        ("safe", CompactLevel::Safe),
        ("balanced", CompactLevel::Balanced),
        ("aggressive", CompactLevel::Aggressive),
    ] {
        let generation = engine.set_compact_level(level);
        let started = Instant::now();
        let tile = engine.tile_png(0, 96, 0, 0, generation)?;
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        println!(
            "compact={name:>10} generation={generation} tile={} bytes ({elapsed:.1} ms)",
            tile.map(|png| png.len()).unwrap_or(0)
        );
    }

    let started = Instant::now();
    let first = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let rects = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let clock = started;
    let first_clone = std::sync::Arc::clone(&first);
    let rects_clone = std::sync::Arc::clone(&rects);
    engine.search_stream(
        "通知",
        Box::new(move |batch| {
            let _ = first_clone.compare_exchange(
                0,
                clock.elapsed().as_millis() as u64 + 1,
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
            );
            rects_clone.fetch_add(
                batch.hits.iter().map(|hit| hit.count).sum::<usize>(),
                std::sync::atomic::Ordering::Relaxed,
            );
            true
        }),
    )?;
    println!(
        "search stream: first batch at {} ms, {} rects in {:.0} ms",
        first
            .load(std::sync::atomic::Ordering::Relaxed)
            .saturating_sub(1),
        rects.load(std::sync::atomic::Ordering::Relaxed),
        started.elapsed().as_secs_f64() * 1000.0
    );
    let hits = engine.search("通知")?;
    println!(
        "search #1: {} pages, {} rects ({:.1} ms)",
        hits.len(),
        hits.iter().map(|h| h.count).sum::<usize>(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    let started = Instant::now();
    let again = engine.search("通知")?;
    println!(
        "search #2: {} pages ({:.1} ms)",
        again.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    let started = Instant::now();
    let short = engine.search("Java")?;
    println!(
        "search java: {} pages, {} rects ({:.1} ms)",
        short.len(),
        short.iter().map(|h| h.count).sum::<usize>(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    println!(
        "search: {} pages, {} rects",
        hits.len(),
        hits.iter().map(|h| h.count).sum::<usize>()
    );
    let started = Instant::now();

    engine.search_stream("通知", Box::new(|_| true))?;
    println!(
        "search stream again: {:.0} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
    let started = Instant::now();

    engine.search_stream("Java", Box::new(|_| true))?;
    println!(
        "search stream java: {:.0} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
    println!("stats: {:?}", engine.stats());
    Ok(())
}

fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47])
}
