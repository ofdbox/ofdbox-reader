//! Extracts the text of a page the same way a drag does, into a UTF-8 file.
//!
//!   cargo run -p ofdbox-reader-engine --example page-text -- <doc> <page-1-based> <out.txt>

use std::fs;
use std::path::PathBuf;

use ofdbox_reader_engine::EngineHandle;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .ok_or("usage: page-text <doc> <page> <out.txt>")?;
    let page_number: usize = args.next().unwrap_or_else(|| "1".to_owned()).parse()?;
    let out = args
        .next()
        .ok_or("usage: page-text <doc> <page> <out.txt>")?;
    let page = page_number.saturating_sub(1);

    let bytes = fs::read(&path)?;
    let name = PathBuf::from(&path)
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document".to_owned());
    let engine = EngineHandle::spawn(None);
    let info = engine.open_bytes(&name, bytes, None)?;
    let (width_mm, height_mm) = info.page_sizes_mm[page];

    let mut report = String::new();
    let mut y = 5.0f64;
    while y < height_mm - 5.0 {
        let start = engine.hit_test(page, 5.0, y)?;
        let end = engine.hit_test(page, width_mm - 5.0, y)?;
        if let (Some(start), Some(end)) = (start, end) {
            let selection = engine.selection(start, end)?;
            if !selection.text.trim().is_empty() {
                report.push_str(&format!("[y={y:.1}] {}\n", selection.text));
            }
        }
        y += 3.0;
    }

    fs::write(&out, report)?;
    println!("wrote {out}");
    Ok(())
}
