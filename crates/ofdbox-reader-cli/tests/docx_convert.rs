//! End-to-end tests for `ofdbox convert` with DOCX input.
//!
//! Writes a Flow IR to DOCX with the library, runs the real binary to convert it to
//! OFD / PNG, then reads the result back for verification.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ofdbox_folio::Document;
use ofdbox_folio::docx::{DocxWriteOptions, write_flow};
use ofdbox_folio::ir::{
    Align, Block, Cell, Column, ColumnWidth, FlowDocument, ImageAsset, ImageBlock, ImageFormat,
    Inline, Metadata, PageSetup, ParaStyle, Paragraph, Row, RowHeightRule, Table, TextRun,
    TextStyle, Twips,
};

const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn workspace(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ofdbox-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn body_style() -> TextStyle {
    TextStyle {
        size: Twips::from_pt(11.0),
        ..TextStyle::default()
    }
}

/// Build a Flow IR with a heading, table, image and footer, and write it to DOCX.
fn sample_docx(path: &Path) {
    let mut flow = FlowDocument::new(Metadata {
        title: Some("CLI sample".to_owned()),
        ..Metadata::default()
    });
    flow.sections[0].setup = PageSetup::a4();

    let mut heading = Paragraph::plain(
        "DOCX to OFD",
        TextStyle {
            size: Twips::from_pt(18.0),
            bold: true,
            ..TextStyle::default()
        },
    );
    heading.heading_level = Some(1);
    flow.push(Block::Paragraph(heading));

    let mut body = Paragraph::new(ParaStyle {
        align: Align::Justify,
        ..ParaStyle::default()
    });
    body.runs.push(inline_text(
        "This body text checks that the text survives the conversion.",
    ));
    flow.push(Block::Paragraph(body));

    let mut table = Table::new(vec![
        Column {
            width: ColumnWidth::Twips(Twips::from_mm(40.0)),
        },
        Column {
            width: ColumnWidth::Twips(Twips::from_mm(40.0)),
        },
    ]);
    table.rows = vec![
        Row {
            cells: vec![cell("A"), cell("B")],
            height: None,
            height_rule: RowHeightRule::AtLeast,
            cant_split: false,
            is_header: true,
        },
        Row::new(vec![cell("Cell 1"), cell("Cell 2")]),
    ];
    flow.push(Block::Table(table));

    let id = flow
        .resources
        .add_image(ImageAsset::new(ImageFormat::Png, Arc::from(TINY_PNG), 1, 1));
    let mut image = ImageBlock::new(id);
    image.size = Some((Twips::from_mm(10.0), Twips::from_mm(10.0)));
    flow.push(Block::Image(image));
    flow.push(Block::PageBreak);
    flow.push(Block::Paragraph(Paragraph::plain(
        "Text on the second page",
        body_style(),
    )));

    let mut footer = Paragraph::plain(
        "Page ",
        TextStyle {
            size: Twips::from_pt(9.0),
            ..TextStyle::default()
        },
    );
    footer.runs.push(ofdbox_folio::ir::Inline::Field(
        ofdbox_folio::ir::Field::new(ofdbox_folio::ir::FieldKind::PageNumber),
    ));
    flow.sections[0].footers.default = Some(ofdbox_folio::ir::HeaderFooter {
        blocks: vec![Block::Paragraph(footer)],
    });

    let bytes = write_flow(&flow, &DocxWriteOptions::default()).expect("write DOCX");
    std::fs::write(path, bytes).expect("save DOCX");
}

fn inline_text(text: &str) -> ofdbox_folio::ir::Inline {
    ofdbox_folio::ir::Inline::Text(TextRun::new(text, body_style()))
}

fn cell(text: &str) -> Cell {
    Cell::new(vec![Block::Paragraph(Paragraph::plain(text, body_style()))])
}

fn run(args: &[&std::ffi::OsStr]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ofdbox"))
        .args(args)
        .output()
        .expect("run ofdbox")
}

#[test]
fn converts_docx_to_ofd() {
    let dir = workspace("ofd");
    let input = dir.join("sample.docx");
    let out = dir.join("out");
    sample_docx(&input);

    let output = run(&[
        "convert".as_ref(),
        "-t".as_ref(),
        "ofd".as_ref(),
        "-o".as_ref(),
        out.as_os_str(),
        input.as_os_str(),
    ]);
    assert!(
        output.status.success(),
        "exit code {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let ofd = out.join("sample.ofd");
    assert!(ofd.is_file(), "should create {}", ofd.display());

    let mut document = Document::open_path(&ofd, Default::default()).expect("open OFD");
    assert!(document.info().page_count >= 1, "at least one page");
    let page = document.page(0).expect("first page");
    let text: String = page
        .text
        .items
        .iter()
        .map(|item| item.run.text.clone())
        .collect();
    // OFD text extraction joins runs without spaces, so compare on a compact form.
    let compact: String = text.split_whitespace().collect();
    assert!(compact.contains("DOCXtoOFD"), "text: {text}");
    assert!(compact.contains("Thisbodytext"), "text: {text}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn page_subset_applies_to_created_pages() {
    let dir = workspace("subset");
    let input = dir.join("sample.docx");
    let out = dir.join("out");
    sample_docx(&input);

    let output = run(&[
        "convert".as_ref(),
        "-t".as_ref(),
        "ofd".as_ref(),
        "--pages".as_ref(),
        "2".as_ref(),
        "-o".as_ref(),
        out.as_os_str(),
        input.as_os_str(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let mut document =
        Document::open_path(out.join("sample.ofd"), Default::default()).expect("open");
    assert_eq!(document.info().page_count, 1, "only page 2 is kept");
    let page = document.page(0).expect("first page");
    let text: String = page
        .text
        .items
        .iter()
        .map(|item| item.run.text.clone())
        .collect();
    let compact: String = text.split_whitespace().collect();
    assert!(compact.contains("Textonthesecondpage"), "text: {text}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn converts_docx_to_png_with_page_subset() {
    let dir = workspace("png");
    let input = dir.join("sample.docx");
    let out = dir.join("out");
    sample_docx(&input);

    let output = run(&[
        "convert".as_ref(),
        "-t".as_ref(),
        "png".as_ref(),
        "--dpi".as_ref(),
        "96".as_ref(),
        "-o".as_ref(),
        out.as_os_str(),
        input.as_os_str(),
    ]);
    assert!(
        output.status.success(),
        "exit code {:?}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );

    for page in 1..=2 {
        let png = out.join("sample").join(format!("page_{page:04}.png"));
        assert!(png.is_file(), "should create {}", png.display());
        let bytes = std::fs::read(&png).expect("read PNG");
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "should be a valid PNG");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn normalizes_docx_to_docx() {
    let dir = workspace("norm");
    let input = dir.join("sample.docx");
    let out = dir.join("out");
    sample_docx(&input);

    let output = run(&[
        "convert".as_ref(),
        "-t".as_ref(),
        "docx".as_ref(),
        "-o".as_ref(),
        out.as_os_str(),
        input.as_os_str(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let normalized = out.join("sample.docx");
    assert!(
        normalized.is_file(),
        "should create {}",
        normalized.display()
    );
    // The normalized file can still be read back and keeps its text.
    let back = ofdbox_folio::docx::read_flow_path(
        &normalized,
        &ofdbox_folio::docx::DocxReadOptions::default(),
    )
    .expect("read back");
    let text: String = back.sections[0]
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Paragraph(paragraph) => Some(paragraph),
            _ => None,
        })
        .flat_map(|paragraph| paragraph.runs.iter())
        .filter_map(|inline| match inline {
            Inline::Text(run) => Some(run.text.clone()),
            _ => None,
        })
        .collect();
    assert!(text.contains("DOCX to OFD"), "text: {text}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn docx_output_requires_docx_input() {
    let dir = workspace("normofd");
    let input = dir.join("sample.docx");
    let out = dir.join("out");
    sample_docx(&input);

    // Convert to OFD first, then try to write DOCX from OFD input.
    let ofd = run(&[
        "convert".as_ref(),
        "-t".as_ref(),
        "ofd".as_ref(),
        "-o".as_ref(),
        out.as_os_str(),
        input.as_os_str(),
    ]);
    assert!(ofd.status.success());
    let output = run(&[
        "convert".as_ref(),
        "-t".as_ref(),
        "docx".as_ref(),
        "-o".as_ref(),
        out.as_os_str(),
        out.join("sample.ofd").as_os_str(),
    ]);
    assert!(
        !output.status.success(),
        "OFD input must not be writable as DOCX"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("only DOCX input"), "stderr: {stderr}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn writes_layout_diagnostics_into_report() {
    let dir = workspace("report");
    let input = dir.join("sample.docx");
    let out = dir.join("out");
    let report = dir.join("report.txt");
    sample_docx(&input);

    let output = run(&[
        "convert".as_ref(),
        "-t".as_ref(),
        "ofd".as_ref(),
        "-o".as_ref(),
        out.as_os_str(),
        "--report".as_ref(),
        report.as_os_str(),
        input.as_os_str(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let text = std::fs::read_to_string(&report).expect("read report");
    assert!(text.contains("done: documents=1"), "report: {text}");
    assert!(text.contains("pages="), "report: {text}");
    // Layout depends on fonts; the report should show which font file was used.
    assert!(
        text.lines().any(|line| line.starts_with("FONT ")),
        "the report should record the actual font: {text}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
