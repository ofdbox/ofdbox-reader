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
    let path = std::env::args().nth(1).ok_or("usage: selftest <document>")?;
    let fonts = [
        ("ofdbox-hei-gb2312.ttf", "../../ui/public/fonts/ofdbox-hei-gb2312.ttf"),
        ("ofdbox-kai-gb2312.ttf", "../../ui/public/fonts/ofdbox-kai-gb2312.ttf"),
        ("ofdbox-song-gb2312.ttf", "../../ui/public/fonts/ofdbox-song-gb2312.ttf"),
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
    let info = engine.open_path(Path::new(&path), None)?;
    let open_ms = started.elapsed().as_secs_f64() * 1000.0;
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
        Some(png) => println!("tile: {} bytes, png={} ({tile_ms:.1} ms)", png.len(), is_png(png)),
        None => println!("tile: None (stale generation or out of range)"),
    }

    let thumb = engine.thumbnail_png(0, 200)?;
    println!("thumbnail: {} bytes, png={}", thumb.len(), is_png(&thumb));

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

    let hits = engine.search("通知")?;
    println!("search: {} pages, {} rects", hits.len(), hits.iter().map(|h| h.count).sum::<usize>());
    println!("stats: {:?}", engine.stats());
    Ok(())
}

fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47])
}
