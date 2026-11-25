//! Extracts text with the same hit-test and selection path the UI uses, into a UTF-8 file.
//!
//!   cargo run -p ofdbox-reader-engine --example page-text -- <doc> <out.txt>

use std::fs;
use std::path::PathBuf;

use ofdbox_reader_engine::EngineHandle;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("usage: page-text <doc> <out.txt>")?;
    let out = args.next().ok_or("usage: page-text <doc> <out.txt>")?;

    let bytes = fs::read(&path)?;
    let name = PathBuf::from(&path)
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document".to_owned());
    let engine = EngineHandle::spawn(None);
    let info = engine.open_bytes(&name, bytes, None)?;
    let (width_mm, _) = info.page_sizes_mm[0];

    let mut report = String::new();
    // Walk down the page, selecting a horizontal band per row, which is what a drag does.
    let mut y = 10.0f64;
    while y < 120.0 {
        let mut line = String::new();
        let mut x = 5.0f64;
        while x < width_mm - 5.0 {
            if let Some(position) = engine.hit_test(0, x, y)? {
                if let Ok(selection) = engine.selection(position, position) {
                    let text: String = selection.text.chars().collect();
                    if !text.trim().is_empty() {
                        line.push_str(&format!("[y={y:.1} x={x:.1}] {text:?}\n"));
                    }
                }
            }
            x += 30.0;
        }
        report.push_str(&line);
        y += 4.0;
    }

    fs::write(&out, report)?;
    println!("wrote {out}");
    Ok(())
}
