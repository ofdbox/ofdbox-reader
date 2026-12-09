//! Times the phases of opening a document, to find why large files feel slow.
//!
//! ```text
//! cargo run -p ofdbox-reader-core --example open-timing -- <file> [--features hayro-syntax]
//! ```
//!
//! The phases mirror what `ofdbox-reader-engine` does when the shell opens a document:
//! read the bytes, parse the container, then build the page-size list and the outline that
//! the UI needs before it can show anything.

use std::time::Instant;

use ofdbox_reader_core::ReaderDocument;

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: open-timing <document>");
        std::process::exit(2);
    };

    let start = Instant::now();
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("cannot read {path}: {error}");
            std::process::exit(1);
        }
    };
    let read = start.elapsed();
    println!(
        "read bytes      {:>9.1} ms  ({:.1} MiB)",
        ms(read),
        mib(bytes.len())
    );

    let start = Instant::now();
    let mut document = match ReaderDocument::open_bytes_with_hints_and_cache(
        bytes,
        None,
        ofdbox_reader_core::OpenHints::default(),
        ofdbox_reader_core::ReaderCacheOptions::default(),
    ) {
        Ok(document) => document,
        Err(error) => {
            eprintln!("cannot open {path}: {error}");
            std::process::exit(1);
        }
    };
    println!("parse container {:>9.1} ms", ms(start.elapsed()));

    let start = Instant::now();
    let count = document.page_count();
    println!(
        "page count      {:>9.1} ms  ({count} pages)",
        ms(start.elapsed())
    );

    // Mirrors what the shell asks for before the first frame: every page size.
    let start = Instant::now();
    let mut sizes = Vec::with_capacity(count);
    for index in 0..count {
        match document.page_size(index) {
            Ok(size) => sizes.push(size),
            Err(error) => {
                println!("page sizes      failed at {index}: {error}");
                break;
            }
        }
    }
    println!(
        "page sizes      {:>9.1} ms  ({} entries)",
        ms(start.elapsed()),
        sizes.len()
    );

    let start = Instant::now();
    let outline = document.outline().len();
    println!(
        "outline         {:>9.1} ms  ({outline} entries)",
        ms(start.elapsed())
    );

    let start = Instant::now();
    let missing = document.has_missing_fonts();
    println!(
        "missing fonts   {:>9.1} ms  ({missing})",
        ms(start.elapsed())
    );

    let start = Instant::now();
    match document.page(0) {
        Ok(_) => println!("first page      {:>9.1} ms", ms(start.elapsed())),
        Err(error) => println!("first page      failed: {error}"),
    }
}

fn ms(duration: std::time::Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn mib(bytes: usize) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}
