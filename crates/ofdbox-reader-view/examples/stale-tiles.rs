//! Checks whether rendering document B right after document A leaks A's pixels into B.
//!
//! ```text
//! cargo run -p ofdbox-reader-view --example stale-tiles -- <first> <second> [page]
//! ```
//!
//! The reported symptom is that areas which should be an image show the *previous*
//! document's page content, so the same tile is rendered three ways: B alone, A then B, and
//! A then B again. The three hashes must match.

use std::time::Instant;

use ofdbox_reader_view::TileSource;
use ofdbox_reader_view::tiles::TileKey;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(first), Some(second)) = (args.next(), args.next()) else {
        eprintln!("usage: stale-tiles <first document> <second document> [page]");
        std::process::exit(2);
    };
    let page: usize = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);

    let first_bytes = read(&first);
    let second_bytes = read(&second);

    // Reference: the second document in a clean source.
    let mut clean = TileSource::new(64 * 1024 * 1024);
    open(&mut clean, second_bytes.clone());
    let reference = render(&mut clean, page, "clean second");
    let reference_hash = hash(&reference);

    // The reported sequence: open the first document, then the second one.
    let mut reused = TileSource::new(64 * 1024 * 1024);
    open(&mut reused, first_bytes);
    let first_render = render(&mut reused, page, "first");
    open(&mut reused, second_bytes.clone());
    let after = render(&mut reused, page, "second after the first");
    let after_hash = hash(&after);

    // A second render of the second document, to see whether it settles.
    let again = render(&mut reused, page, "second again");
    let again_hash = hash(&again);

    println!("first document tile : {} bytes", first_render.len());
    println!(
        "reference  (clean)  : {} bytes, hash {reference_hash:016x}",
        reference.len()
    );
    println!(
        "second after first  : {} bytes, hash {after_hash:016x}",
        after.len()
    );
    println!(
        "second rendered again: {} bytes, hash {again_hash:016x}",
        again.len()
    );

    if reference_hash != after_hash {
        let differing = after
            .iter()
            .zip(reference.iter())
            .filter(|(left, right)| left != right)
            .count();
        println!(
            "MISMATCH: {differing} of {} bytes differ from the clean render",
            reference.len().min(after.len())
        );
        report_bbox(&reference, &after);
        std::process::exit(1);
    }
    println!("OK: the second document renders identically after another one");
}

fn read(path: &str) -> Vec<u8> {
    match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("cannot read {path}: {error}");
            std::process::exit(2);
        }
    }
}

fn open(source: &mut TileSource, bytes: Vec<u8>) {
    let started = Instant::now();
    match source.open_bytes(bytes) {
        Ok(count) => println!("opened: {count} pages in {:?}", started.elapsed()),
        Err(error) => {
            eprintln!("cannot open: {error}");
            std::process::exit(2);
        }
    }
}

fn render(source: &mut TileSource, page: usize, label: &str) -> Vec<u8> {
    let generation = source.core().generation();
    let key = TileKey::new(page, 96, 0, 0);
    let started = Instant::now();
    match source.tile_rgba(key, generation) {
        Ok(Some(image)) => {
            println!("{label}: rendered in {:?}", started.elapsed());
            image.data.clone()
        }
        Ok(None) => {
            eprintln!("{label}: the source rejected the tile as stale");
            std::process::exit(2);
        }
        Err(error) => {
            eprintln!("{label}: render failed: {error}");
            std::process::exit(2);
        }
    }
}

fn hash(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Prints the bounding box and share of the pixels that differ, to see whether the leftover
/// mismatch is one image or spread over the page.
fn report_bbox(reference: &[u8], other: &[u8]) {
    const WIDTH: usize = 1024; // tiles are square here; any layout works for a bbox
    let pixels = reference.len().min(other.len()) / 4;
    let mut min_x = usize::MAX;
    let mut min_y = usize::MAX;
    let mut max_x = 0;
    let mut max_y = 0;
    let mut changed = 0;
    for index in 0..pixels {
        let base = index * 4;
        if reference[base..base + 4] != other[base..base + 4] {
            changed += 1;
            let x = index % WIDTH;
            let y = index / WIDTH;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    if changed > 0 {
        println!(
            "differing pixels: {changed} of {pixels} ({:.2}%), bbox x {min_x}..={max_x}, y {min_y}..={max_y}",
            changed as f64 * 100.0 / pixels as f64
        );
    }
}
