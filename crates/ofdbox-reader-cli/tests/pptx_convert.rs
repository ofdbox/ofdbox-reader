//! End-to-end tests for `ofdbox convert` with PPTX input.
//!
//! The deck is built in memory, so the test has no sample file to ship.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const PRESENTATIONML: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const OFFICE_DOCUMENT: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
const SLIDE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide";

fn workspace(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ofdbox-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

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

fn sample_pptx(path: &Path) {
    std::fs::write(path, deck()).expect("save PPTX");
}

fn run(args: &[&std::ffi::OsStr]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ofdbox"))
        .args(args)
        .output()
        .expect("run ofdbox")
}

#[test]
fn converts_pptx_to_pdf() {
    let dir = workspace("pptx-pdf");
    let input = dir.join("sample.pptx");
    let out = dir.join("out");
    sample_pptx(&input);

    let output = run(&[
        "convert".as_ref(),
        "-t".as_ref(),
        "pdf".as_ref(),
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

    let pdf = out.join("sample.pdf");
    assert!(pdf.is_file(), "should create {}", pdf.display());
    let bytes = std::fs::read(&pdf).expect("read PDF");
    assert!(bytes.starts_with(b"%PDF"), "not a PDF: {:?}", &bytes[..8]);
    let _ = std::fs::remove_dir_all(&dir);
}
