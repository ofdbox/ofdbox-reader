//! Opening Markdown documents through the reader session.

use ofdbox_reader_core::{OpenHints, ReaderDocument, SourceFormat};

const SOURCE: &str = "# 标题\n\n正文包含**加粗**、`代码`与[链接](https://example.com)。\n\n- 第一项\n- 第二项\n\n| 列 | 值 |\n|---|---|\n| a | 1 |\n\n```rust\nfn main() {}\n```\n";

/// 1x1 transparent PNG.
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x62, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn hints(base_dir: Option<std::path::PathBuf>) -> OpenHints {
    OpenHints {
        format: Some(SourceFormat::Markdown),
        base_dir,
    }
}

#[test]
fn opens_markdown_and_renders_the_first_page() {
    let mut document =
        ReaderDocument::open_bytes_with_hints(SOURCE.as_bytes().to_vec(), None, hints(None))
            .expect("open markdown");
    assert!(document.page_count() >= 1);
    let text = document.page_text(0).expect("page text");
    assert!(text.contains("标题"), "{text}");
    assert!(text.contains("加粗"), "{text}");
    assert!(text.contains("代码"), "{text}");
    let rendered = document.render_page(0, 96.0).expect("render page");
    assert!(rendered.width > 0 && rendered.height > 0);
    assert!(rendered.png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(
        !document.outline().is_empty(),
        "headings should become outline entries"
    );
    let hits = document.search("加粗").expect("search");
    assert!(!hits.is_empty(), "search should find text in the layout");
}

#[test]
fn markdown_requires_an_explicit_format() {
    let error = match ReaderDocument::open_bytes(SOURCE.as_bytes().to_vec()) {
        Ok(_) => panic!("markdown must not open without an explicit format"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("unsupported document format"),
        "{error}"
    );
}

#[test]
fn relative_images_resolve_against_the_base_directory() {
    let dir = std::env::temp_dir().join(format!("ofdbox-reader-markdown-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    std::fs::write(dir.join("dot.png"), TINY_PNG).expect("write image");
    let source = "![dot](dot.png)\n";
    let mut document = ReaderDocument::open_bytes_with_hints(
        source.as_bytes().to_vec(),
        None,
        hints(Some(dir.clone())),
    )
    .expect("open markdown with image");
    let rendered = document.render_page(0, 96.0).expect("render page");
    assert!(rendered.png.starts_with(b"\x89PNG\r\n\x1a\n"));
    let _ = std::fs::remove_dir_all(dir);
}
