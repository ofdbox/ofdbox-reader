//! Opening PPTX documents through the reader session.
//!
//! The deck is built in memory, so the test has no sample file to ship and no
//! PowerPoint installation to depend on.

use std::io::{Cursor, Write};

use ofdbox_reader_core::{ReaderDocument, ReaderSession, SourceFormat};

const PRESENTATIONML: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const OFFICE_DOCUMENT: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
const SLIDE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide";

/// Zip the parts into a package.
fn package(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, body) in parts {
            writer.start_file(*name, options).expect("start part");
            writer.write_all(body.as_bytes()).expect("write part");
        }
        writer.finish().expect("finish package");
    }
    buffer.into_inner()
}

/// A one-slide deck with a title-shaped text box.
fn deck() -> Vec<u8> {
    let presentation = format!(
        r#"<p:presentation xmlns:p="{PRESENTATIONML}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
             <p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst>
             <p:sldSz cx="12192000" cy="6858000"/>
           </p:presentation>"#
    );
    let slide = format!(
        r#"<p:sld xmlns:p="{PRESENTATIONML}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
             <p:cSld><p:spTree>
               <p:sp><p:nvSpPr><p:cNvPr id="2" name="Title 1"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>
                 <p:spPr><a:xfrm><a:off x="914400" y="914400"/><a:ext cx="7315200" cy="1828800"/></a:xfrm>
                   <a:prstGeom prst="rect"/><a:solidFill><a:srgbClr val="1F4E79"/></a:solidFill></p:spPr>
                 <p:txBody><a:bodyPr/><a:lstStyle/>
                   <a:p><a:r><a:rPr sz="2400"><a:latin typeface="Arial"/></a:rPr><a:t>Hello PPTX</a:t></a:r></a:p>
                 </p:txBody></p:sp>
             </p:spTree></p:cSld>
           </p:sld>"#
    );
    let parts = [
        (
            "_rels/.rels".to_owned(),
            format!(
                r#"<Relationships xmlns="{RELATIONSHIPS}">
                     <Relationship Id="rId1" Type="{OFFICE_DOCUMENT}" Target="ppt/presentation.xml"/>
                   </Relationships>"#
            ),
        ),
        ("ppt/presentation.xml".to_owned(), presentation),
        (
            "ppt/_rels/presentation.xml.rels".to_owned(),
            format!(
                r#"<Relationships xmlns="{RELATIONSHIPS}">
                     <Relationship Id="rId2" Type="{SLIDE}" Target="slides/slide1.xml"/>
                   </Relationships>"#
            ),
        ),
        ("ppt/slides/slide1.xml".to_owned(), slide),
    ];
    let owned: Vec<(&str, &str)> = parts
        .iter()
        .map(|(name, body)| (name.as_str(), body.as_str()))
        .collect();
    package(&owned)
}

#[test]
fn opens_a_pptx_and_renders_the_slide() {
    let mut document = ReaderDocument::open_bytes(deck()).expect("open PPTX");
    assert_eq!(document.format(), SourceFormat::Pptx);
    assert_eq!(document.page_count(), 1);
    let size = document.page_size(0).expect("page size");
    assert!(size.0 > 300.0);
    let rendered = document.render_page(0, 96.0).expect("render slide");
    assert!(rendered.width > 0 && rendered.height > 0);
    assert!(rendered.png.starts_with(b"\x89PNG\r\n\x1a\n"));
}

#[test]
fn relayout_reopens_a_pptx() {
    let mut session = ReaderSession::default();
    let count = session.open_bytes(deck()).expect("open PPTX");
    assert_eq!(count, 1);
    assert_eq!(session.relayout().expect("relayout"), count);
    assert_eq!(session.page_count(), count);
}
