//! Outline round-trip test across OFD -> PDF -> OFD conversion.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ofdbox_folio::ir::{
    Destination, FixedDocument, Group, OutlineItem, Page, PageInfo, Point, Rect, Rotation, Scene,
    Size,
};
use ofdbox_folio::ofd::{OfdWriteOptions, write_fixed};
use ofdbox_folio::{Document, OpenOptions};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ofdbox-outline-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn sample_page() -> Page {
    Page::new(
        PageInfo {
            media_box: Rect::new(0.0, 0.0, 100.0, 100.0),
            crop_box: Rect::new(0.0, 0.0, 100.0, 100.0),
            rotation: Rotation::None,
            label: None,
        },
        Scene {
            size: Size::new(100.0, 100.0),
            root: Group::default(),
            diagnostics: Vec::new(),
        },
    )
}

fn source_ofd(dir: &Path) -> PathBuf {
    let mut document = FixedDocument::default();
    for _ in 0..3 {
        document.pages.push(sample_page());
    }
    document.outline.push(OutlineItem {
        title: "Section 1".to_owned(),
        destination: Destination {
            page: 0,
            point: Point::new(0.0, 0.0),
        },
        children: Vec::new(),
    });
    document.outline.push(OutlineItem {
        title: "Section 2".to_owned(),
        destination: Destination {
            page: 2,
            point: Point::new(5.0, 6.0),
        },
        children: vec![OutlineItem {
            title: "Appendix".to_owned(),
            destination: Destination {
                page: 2,
                point: Point::new(0.0, 0.0),
            },
            children: Vec::new(),
        }],
    });
    let bytes = write_fixed(&document, &OfdWriteOptions::default()).expect("write ofd");
    let path = dir.join("outline.ofd");
    std::fs::write(&path, bytes).expect("write source");
    path
}

fn run_convert(input: &Path, format: &str, output: &Path, extra: &[&str]) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ofdbox"));
    command
        .arg("convert")
        .arg(input)
        .arg("-t")
        .arg(format)
        .arg("-o")
        .arg(output)
        .arg("--force")
        .args(extra);
    let result = command.output().expect("run cli");
    assert!(
        result.status.success(),
        "conversion failed: {}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
#[ignore = "the hayro PDF backend does not read outlines yet"]
fn carries_outline_through_pdf_round_trip() {
    let root = temp_dir("roundtrip");
    let source = source_ofd(&root);

    run_convert(&source, "pdf", &root.join("pdf"), &[]);
    let pdf = root.join("pdf").join("outline.pdf");
    assert!(pdf.is_file(), "missing output PDF");

    run_convert(&pdf, "ofd", &root.join("ofd"), &["--vector"]);
    let ofd = root.join("ofd").join("outline.ofd");
    assert!(ofd.is_file(), "missing output OFD");

    let document = Document::open_path(&ofd, OpenOptions::default()).expect("open result");
    let outline = &document.info().outline;
    assert_eq!(outline.len(), 2, "outline: {outline:?}");
    assert_eq!(outline[0].title, "Section 1");
    assert_eq!(outline[0].destination.page, 0);
    assert_eq!(outline[1].title, "Section 2");
    assert_eq!(outline[1].destination.page, 2);
    assert_eq!(outline[1].children.len(), 1);
    assert_eq!(outline[1].children[0].title, "Appendix");
    assert_eq!(outline[1].children[0].destination.page, 2);

    let _ = Arc::new(());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore = "the hayro PDF backend does not read outlines yet"]
fn keeps_only_selected_pages_in_outline() {
    let root = temp_dir("selected");
    let source = source_ofd(&root);

    // Export page 1 only: section 2 is on page 3 and must be trimmed with its children.
    run_convert(&source, "pdf", &root.join("pdf"), &["--pages", "1"]);
    let pdf = root.join("pdf").join("outline.pdf");

    run_convert(&pdf, "ofd", &root.join("ofd"), &["--vector"]);
    let ofd = root.join("ofd").join("outline.ofd");
    let document = Document::open_path(&ofd, OpenOptions::default()).expect("open result");
    let outline = &document.info().outline;
    assert_eq!(outline.len(), 1, "outline: {outline:?}");
    assert_eq!(outline[0].title, "Section 1");
    assert_eq!(outline[0].destination.page, 0);

    let _ = std::fs::remove_dir_all(&root);
}
