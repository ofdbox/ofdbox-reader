//! `ofdbox convert` 对 DOCX 输入的端到端测试。
//!
//! 用库把一份 Flow IR 写成 DOCX，再跑真正的可执行文件转成 OFD / PNG，最后读回校验。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ofdbox_folio::Document;
use ofdbox_folio::docx::{DocxWriteOptions, write_flow};
use ofdbox_folio::ir::{
    Align, Block, Cell, Column, ColumnWidth, FlowDocument, ImageAsset, ImageBlock, ImageFormat,
    Inline, Metadata, PageSetup, ParaStyle, Paragraph, Row, Table, TextRun, TextStyle, Twips,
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
    std::fs::create_dir_all(&dir).expect("创建临时目录");
    dir
}

fn body_style() -> TextStyle {
    TextStyle {
        size: Twips::from_pt(11.0),
        ..TextStyle::default()
    }
}

/// 构造一份带标题、表格、图片和页脚的 Flow IR，并写成 DOCX。
fn sample_docx(path: &Path) {
    let mut flow = FlowDocument::new(Metadata {
        title: Some("CLI 样本".to_owned()),
        ..Metadata::default()
    });
    flow.sections[0].setup = PageSetup::a4();

    let mut heading = Paragraph::plain(
        "DOCX 转 OFD",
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
    body.runs
        .push(inline_text("这一段正文用来确认转换后的文字还在。"));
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
            cells: vec![cell("甲"), cell("乙")],
            height: None,
            is_header: true,
        },
        Row::new(vec![cell("单元一"), cell("单元二")]),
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
        "第二页的文字",
        body_style(),
    )));

    let mut footer = Paragraph::plain(
        "第 ",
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

    let bytes = write_flow(&flow, &DocxWriteOptions::default()).expect("写 DOCX");
    std::fs::write(path, bytes).expect("保存 DOCX");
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
        .expect("运行 ofdbox")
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
        "退出码 {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let ofd = out.join("sample.ofd");
    assert!(ofd.is_file(), "应生成 {}", ofd.display());

    let mut document = Document::open_path(&ofd, Default::default()).expect("打开 OFD");
    assert!(document.info().page_count >= 1, "至少一页");
    let page = document.page(0).expect("第一页");
    let text: String = page
        .text
        .items
        .iter()
        .map(|item| item.run.text.clone())
        .collect();
    assert!(text.contains("DOCX") && text.contains("转"), "文字: {text}");
    assert!(text.contains("这一段正文"), "文字: {text}");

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
        Document::open_path(out.join("sample.ofd"), Default::default()).expect("打开");
    assert_eq!(document.info().page_count, 1, "只保留第 2 页");
    let page = document.page(0).expect("第一页");
    let text: String = page
        .text
        .items
        .iter()
        .map(|item| item.run.text.clone())
        .collect();
    assert!(text.contains("第二页的文字"), "文字: {text}");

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
        "退出码 {:?}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );

    for page in 1..=2 {
        let png = out.join("sample").join(format!("page_{page:04}.png"));
        assert!(png.is_file(), "应生成 {}", png.display());
        let bytes = std::fs::read(&png).expect("读 PNG");
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "应是合法 PNG");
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
    assert!(normalized.is_file(), "应生成 {}", normalized.display());
    // 归一化后的文件仍能被读入器解析，且文字保留。
    let back = ofdbox_folio::docx::read_flow_path(
        &normalized,
        &ofdbox_folio::docx::DocxReadOptions::default(),
    )
    .expect("回读");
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
    assert!(text.contains("DOCX 转 OFD"), "文字: {text}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn docx_output_requires_docx_input() {
    let dir = workspace("normofd");
    let input = dir.join("sample.docx");
    let out = dir.join("out");
    sample_docx(&input);

    // 先转成 OFD，再用 OFD 输入尝试输出 DOCX。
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
    assert!(!output.status.success(), "OFD 输入不应能写 DOCX");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("只有 DOCX 输入"), "stderr: {stderr}");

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

    let text = std::fs::read_to_string(&report).expect("读报告");
    assert!(text.contains("完成: 文档=1"), "报告: {text}");
    assert!(text.contains("页="), "报告: {text}");
    // 排版结果依赖字体，报告里要能看出实际用了哪个字体文件。
    assert!(
        text.lines().any(|line| line.starts_with("FONT ")),
        "报告应记录实际字体: {text}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
