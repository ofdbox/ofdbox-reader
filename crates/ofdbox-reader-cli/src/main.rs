mod font;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use font::SystemFonts;

/// Font directories given with --font-dir; empty means the system ones.
static FONT_DIRS: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
use ofdbox_folio::docx::{
    DocxReadOptions, DocxWriteOptions, read_flow_path, write_flow_with_report,
};
use ofdbox_folio::ir::{
    Destination, FixedDocument, Group, ImageAsset, ImageElement, ImageFormat, Matrix, OutlineItem,
    Page, Point, Rect, Report, ResourceStore, Scene, SourceFormat,
};
use ofdbox_folio::layout::{LayoutOptions, layout_with};
use ofdbox_folio::render::{CpuRenderer, RasterTarget, RenderOptions};
use ofdbox_folio::{Document, OpenOptions};

#[derive(Parser)]
#[command(
    name = "ofdbox",
    version,
    about = "OFD / PDF / DOCX / PPTX / PNG batch converter"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Convert files or directories in batch.
    Convert(ConvertArgs),
    /// Write the laid-out text of each page as JSON, for comparing against another
    /// implementation.
    DumpPages(DumpPagesArgs),
}

#[derive(Args)]
struct DumpPagesArgs {
    /// Document to lay out.
    input: PathBuf,
    /// Where the JSON goes.
    #[arg(long)]
    out: PathBuf,
    /// Directory searched for substitute fonts instead of the system ones; repeatable.
    #[arg(long = "font-dir")]
    font_dirs: Vec<PathBuf>,
}

#[derive(Clone, Copy, ValueEnum)]
enum InputFormat {
    Ofd,
    Pdf,
    /// Word documents: read into Flow IR, lay out, then write the target format.
    Docx,
    /// PowerPoint presentations: compose the slides, typeset them, then write the target format.
    Pptx,
}

#[derive(Clone, Copy, ValueEnum)]
enum OutputFormat {
    Ofd,
    Pdf,
    Png,
    /// DOCX normalization: DOCX -> Flow IR -> DOCX (DOCX input only).
    Docx,
}

#[derive(Parser)]
struct ConvertArgs {
    /// Input files or directories; repeatable.
    #[arg(required = true)]
    inputs: Vec<PathBuf>,

    /// Target format.
    #[arg(short = 't', long, value_enum)]
    to: OutputFormat,

    /// Input format; detected from the extension when omitted.
    #[arg(short = 'f', long, value_enum)]
    from: Option<InputFormat>,

    /// Output directory.
    #[arg(short = 'o', long, default_value = "converted")]
    output: PathBuf,

    /// Page range, e.g. 1-3,5; all pages by default.
    #[arg(long, default_value = "1-")]
    pages: String,

    /// PNG render DPI.
    #[arg(long, default_value_t = 144.0)]
    dpi: f64,

    /// Keep vector content when converting PDF/PPTX to OFD; rasterizes at 144 DPI by default (not applicable to DOCX input).
    #[arg(long)]
    vector: bool,

    /// Overwrite existing files; by default a new name is chosen automatically.
    #[arg(long)]
    force: bool,

    /// Do not recurse into subdirectories.
    #[arg(long)]
    no_recursive: bool,

    /// Print only errors and the summary.
    #[arg(long)]
    quiet: bool,

    /// Write the summary and failure details to a file.
    #[arg(long)]
    report: Option<PathBuf>,

    /// Directory searched for substitute fonts instead of the system ones; repeatable.
    #[arg(long = "font-dir")]
    font_dirs: Vec<PathBuf>,
}

struct Stats {
    docs: usize,
    pages: usize,
    failed: usize,
    skipped: Vec<String>,
    diagnostics: BTreeMap<String, usize>,
    /// Render diagnostics written to `--report` (skipped images, degraded masks).
    render_notes: Vec<String>,
    /// DOCX read/layout diagnostics written to `--report`.
    layout_notes: Vec<String>,
    /// Family name -> actual font file, written to `--report`.
    fonts: BTreeMap<String, String>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = match Cli::parse().command {
        Command::Convert(args) => args,
        Command::DumpPages(args) => return dump_pages(args),
    };
    // The engine asks this list first when a document names a font it does not embed.
    let _ = FONT_DIRS.set(args.font_dirs.clone());
    if !(args.dpi.is_finite() && args.dpi > 0.0) {
        anyhow::bail!("--dpi must be a positive number");
    }
    let pages = PageSpec::parse(&args.pages)?;
    fs::create_dir_all(&args.output).with_context(|| {
        format!(
            "failed to create output directory {}",
            args.output.display()
        )
    })?;
    let mut files = Vec::new();
    for input in &args.inputs {
        if input.is_file() {
            files.push((input.clone(), PathBuf::new()));
        } else if input.is_dir() {
            collect_files(input, input, args.from, args.no_recursive, &mut files);
        } else {
            anyhow::bail!("input does not exist: {}", input.display());
        }
    }
    files.sort();
    files.dedup();
    if files.is_empty() {
        anyhow::bail!("no convertible input files found");
    }

    let mut stats = Stats {
        docs: 0,
        pages: 0,
        failed: 0,
        skipped: Vec::new(),
        diagnostics: BTreeMap::new(),
        render_notes: Vec::new(),
        layout_notes: Vec::new(),
        fonts: BTreeMap::new(),
    };
    let mut used = HashSet::new();
    let started = std::time::Instant::now();
    for (file, relative) in &files {
        let file_started = std::time::Instant::now();
        let format = match args.from {
            Some(format) => format,
            None => match extension(file).as_str() {
                "ofd" => InputFormat::Ofd,
                "pdf" => InputFormat::Pdf,
                "docx" => InputFormat::Docx,
                "pptx" => InputFormat::Pptx,
                _ => {
                    stats
                        .skipped
                        .push(format!("{}: unrecognized format", file.display()));
                    continue;
                }
            },
        };
        let stem = unique_stem(file, &mut used);
        let label = file.display().to_string();
        let result = convert(
            file,
            format,
            args.to,
            &args.output,
            relative,
            &stem,
            &pages,
            args.dpi,
            args.vector,
            args.force,
            &mut stats,
        );
        match result {
            Ok(page_count) => {
                stats.docs += 1;
                stats.pages += page_count;
                if !args.quiet {
                    let unit = if matches!(args.to, OutputFormat::Docx) {
                        "blocks"
                    } else {
                        "pages"
                    };
                    println!(
                        "{label}: {page_count} {unit} -> {}/{} ({:.2}s)",
                        relative.display(),
                        stem,
                        file_started.elapsed().as_secs_f64()
                    );
                }
            }
            Err(error) => {
                stats.failed += 1;
                stats.skipped.push(format!("{label}: {error:#}"));
                if !args.quiet {
                    eprintln!("{label}: {error:#}");
                }
            }
        }
    }
    let elapsed = started.elapsed().as_secs_f64();
    let summary = format!(
        "done: documents={} pages={} failed={} skipped={} elapsed={elapsed:.2}s docs/s={:.2} pages/s={:.2}",
        stats.docs,
        stats.pages,
        stats.failed,
        stats.skipped.len(),
        stats.docs as f64 / elapsed.max(0.001),
        stats.pages as f64 / elapsed.max(0.001)
    );
    eprintln!("{summary}");
    if !stats.diagnostics.is_empty() {
        eprintln!(
            "diagnostics: {}",
            stats
                .diagnostics
                .iter()
                .map(|(code, count)| format!("{code}={count}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    if let Some(report) = args.report {
        let mut text = format!("{summary}\n");
        for (code, count) in &stats.diagnostics {
            text.push_str(&format!("{code}: {count}\n"));
        }
        for note in &stats.render_notes {
            text.push_str(&format!("RENDER {note}\n"));
        }
        for note in &stats.layout_notes {
            text.push_str(&format!("LAYOUT {note}\n"));
        }
        for (family, path) in &stats.fonts {
            text.push_str(&format!("FONT {family} -> {path}\n"));
        }
        for item in &stats.skipped {
            text.push_str(&format!("FAILED {item}\n"));
        }
        fs::write(&report, text)
            .with_context(|| format!("failed to write report {}", report.display()))?;
    }
    if stats.failed > 0 {
        std::process::exit(1);
    }
    Ok(())
}

/// Lay a document out and write the text of every page with its position, so the result can be
/// compared paragraph by paragraph against another implementation.
fn dump_pages(args: DumpPagesArgs) -> Result<()> {
    let _ = FONT_DIRS.set(args.font_dirs.clone());
    let mut stats = Stats {
        docs: 0,
        pages: 0,
        failed: 0,
        skipped: Vec::new(),
        diagnostics: BTreeMap::new(),
        render_notes: Vec::new(),
        layout_notes: Vec::new(),
        fonts: BTreeMap::new(),
    };
    let fixed = create_fixed(&args.input, &mut stats)?;
    let mut pages: Vec<Vec<(f64, f64, String)>> = Vec::new();
    for page in &fixed.pages {
        let mut texts = Vec::new();
        collect_texts(&page.content.root.children, &mut texts);
        texts.sort_by(|left, right| {
            left.0
                .partial_cmp(&right.0)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        pages.push(texts);
    }
    let mut json = String::from("{\"pages\":[");
    for (index, texts) in pages.iter().enumerate() {
        if index > 0 {
            json.push(',');
        }
        json.push_str(&format!("{{\"page\":{},\"texts\":[", index + 1));
        for (order, (y, x, text)) in texts.iter().enumerate() {
            if order > 0 {
                json.push(',');
            }
            json.push_str(&format!(
                "{{\"y\":{y:.2},\"x\":{x:.2},\"text\":{}}}",
                json_string(text)
            ));
        }
        json.push_str("]}");
    }
    json.push_str("]}");
    std::fs::write(&args.out, json)
        .with_context(|| format!("failed to write {}", args.out.display()))?;
    println!("pages={} -> {}", pages.len(), args.out.display());
    Ok(())
}

fn collect_texts(elements: &[ofdbox_folio::ir::Element], out: &mut Vec<(f64, f64, String)>) {
    for element in elements {
        match element {
            ofdbox_folio::ir::Element::Text(text) => {
                out.push((text.transform.f, text.transform.e, text.run.text.clone()));
            }
            ofdbox_folio::ir::Element::Group(group) => collect_texts(&group.children, out),
            _ => {}
        }
    }
}

/// Minimal JSON string encoding: the text layer may hold quotes and backslashes.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other if (other as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", other as u32)),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[allow(clippy::too_many_arguments)]
fn convert(
    file: &Path,
    from: InputFormat,
    to: OutputFormat,
    output: &Path,
    relative: &Path,
    stem: &str,
    pages: &PageSpec,
    dpi: f64,
    vector: bool,
    force: bool,
    stats: &mut Stats,
) -> Result<usize> {
    if matches!(to, OutputFormat::Docx) {
        if !matches!(from, InputFormat::Docx) {
            anyhow::bail!("only DOCX input can be written as DOCX");
        }
        return normalize_docx(file, output, relative, stem, force, stats);
    }
    if matches!(from, InputFormat::Docx) {
        return convert_docx(file, to, output, relative, stem, pages, dpi, force, stats);
    }
    match (from, to) {
        (InputFormat::Ofd, OutputFormat::Pdf) | (InputFormat::Pptx, OutputFormat::Pdf) => {
            convert_to_pdf(file, from, output, relative, stem, pages, force, stats)
        }
        (InputFormat::Ofd, OutputFormat::Png)
        | (InputFormat::Pdf, OutputFormat::Png)
        | (InputFormat::Pptx, OutputFormat::Png) => {
            convert_to_png(file, from, output, relative, stem, pages, dpi, force, stats)
        }
        (InputFormat::Pdf, OutputFormat::Ofd) | (InputFormat::Pptx, OutputFormat::Ofd) => {
            convert_to_ofd(
                file, from, output, relative, stem, pages, vector, force, stats,
            )
        }
        (InputFormat::Ofd, OutputFormat::Ofd) | (InputFormat::Pdf, OutputFormat::Pdf) => {
            anyhow::bail!("input and output formats are identical")
        }
        (InputFormat::Ofd | InputFormat::Pdf | InputFormat::Pptx, OutputFormat::Docx) => {
            anyhow::bail!("only DOCX input can be written as DOCX")
        }
        (InputFormat::Docx, _) => unreachable!("DOCX returns early on the previous line"),
    }
}

/// DOCX input: read into Flow IR -> lay out -> write OFD / PDF / PNG.
///
/// Unlike other inputs the layout is **computed**: lay out first, then export like a normal document.
#[allow(clippy::too_many_arguments)]
fn convert_docx(
    file: &Path,
    to: OutputFormat,
    output: &Path,
    relative: &Path,
    stem: &str,
    pages: &PageSpec,
    dpi: f64,
    force: bool,
    stats: &mut Stats,
) -> Result<usize> {
    let fixed = create_fixed(file, stats)?;
    let fixed = select_fixed_pages(fixed, pages)?;
    let page_count = fixed.pages.len();
    match to {
        OutputFormat::Ofd => {
            let bytes = ofdbox_folio::ofd::write_fixed(
                &fixed,
                &ofdbox_folio::ofd::OfdWriteOptions::default(),
            )?;
            let path = target_path(output, relative, stem, "ofd", force);
            fs::write(&path, bytes)
                .with_context(|| format!("failed to write {}", path.display()))?;
        }
        OutputFormat::Pdf => {
            let bytes =
                ofdbox_folio::pdf::write_fixed(&fixed, &ofdbox_folio::pdf::PdfOptions::default())?;
            let path = target_path(output, relative, stem, "pdf", force);
            fs::write(&path, bytes)
                .with_context(|| format!("failed to write {}", path.display()))?;
        }
        OutputFormat::Png => {
            let mut renderer = CpuRenderer::new(RenderOptions::default());
            for (index, page) in fixed.pages.iter().enumerate() {
                let target = png_path(output, relative, stem, index + 1, page_count > 1, force);
                render_png(&mut renderer, page, &target, dpi)?;
                record_render_diagnostics(stats, file, index, renderer.take_report());
            }
        }
        OutputFormat::Docx => unreachable!("DOCX output is handled at the convert entry point"),
    }
    Ok(page_count)
}

/// DOCX normalization: read into Flow IR and write back as DOCX (no layout).
fn normalize_docx(
    file: &Path,
    output: &Path,
    relative: &Path,
    stem: &str,
    force: bool,
    stats: &mut Stats,
) -> Result<usize> {
    let flow = read_flow_path(file, &DocxReadOptions::default())
        .with_context(|| format!("failed to read DOCX {}", file.display()))?;
    for diagnostic in &flow.report.diagnostics {
        let name = format!("{:?}", diagnostic.code);
        *stats.diagnostics.entry(name).or_insert(0) += 1;
        stats
            .layout_notes
            .push(format!("{} read: {}", file.display(), diagnostic.message));
    }
    let (bytes, report) = write_flow_with_report(&flow, &DocxWriteOptions::default())
        .with_context(|| format!("failed to write DOCX {}", file.display()))?;
    for diagnostic in &report.diagnostics {
        let name = format!("{:?}", diagnostic.code);
        *stats.diagnostics.entry(name).or_insert(0) += 1;
        stats
            .layout_notes
            .push(format!("{} write: {}", file.display(), diagnostic.message));
    }
    let path = target_path(output, relative, stem, "docx", force);
    fs::write(&path, bytes).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(flow
        .sections
        .iter()
        .map(|section| section.blocks.len())
        .sum())
}

/// Read DOCX, lay it out into Fixed IR and record both levels of diagnostics.
fn create_fixed(file: &Path, stats: &mut Stats) -> Result<FixedDocument> {
    let flow = read_flow_path(file, &DocxReadOptions::default())
        .with_context(|| format!("failed to read DOCX {}", file.display()))?;
    for diagnostic in &flow.report.diagnostics {
        let name = format!("{:?}", diagnostic.code);
        *stats.diagnostics.entry(name).or_insert(0) += 1;
        stats
            .layout_notes
            .push(format!("{} read: {}", file.display(), diagnostic.message));
    }
    let mut fonts = SystemFonts::new();
    let mut fixed = layout_with(&flow, &mut fonts, LayoutOptions::default())
        .with_context(|| format!("layout failed {}", file.display()))?;
    // Record the font files actually used: they decide pagination and line breaks, so report them.
    for font in fonts.used_fonts() {
        stats
            .fonts
            .entry(font.family)
            .or_insert_with(|| font.path.display().to_string());
    }
    for diagnostic in &fixed.report.diagnostics {
        let name = format!("{:?}", diagnostic.code);
        *stats.diagnostics.entry(name).or_insert(0) += 1;
        stats
            .layout_notes
            .push(format!("{} layout: {}", file.display(), diagnostic.message));
    }
    fixed.metadata.title = flow
        .metadata
        .title
        .clone()
        .or_else(|| fixed.metadata.title.clone());
    Ok(fixed)
}

/// Trim the layout to the page subset; the outline is remapped.
fn select_fixed_pages(mut fixed: FixedDocument, pages: &PageSpec) -> Result<FixedDocument> {
    let total = fixed.pages.len();
    let selected = pages.select(total);
    if selected.is_empty() {
        anyhow::bail!("page out of range (total {total} pages)");
    }
    if selected.len() == total {
        return Ok(fixed);
    }
    let index_map = output_index_map(&selected);
    fixed.pages = selected
        .iter()
        .map(|index| fixed.pages[*index].clone())
        .collect();
    fixed.outline = remap_outline(&fixed.outline, &index_map);
    Ok(fixed)
}

fn open_document(file: &Path, format: InputFormat) -> Result<Document> {
    let font_provider: Box<dyn ofdbox_folio::ir::FontProvider> = match FONT_DIRS.get() {
        Some(dirs) if !dirs.is_empty() => Box::new(SystemFonts::with_dirs(dirs.clone())),
        _ => Box::new(SystemFonts::new()),
    };
    Ok(Document::open_path(
        file,
        OpenOptions {
            format: Some(match format {
                InputFormat::Ofd => SourceFormat::Ofd,
                InputFormat::Pdf => SourceFormat::Pdf,
                InputFormat::Docx => anyhow::bail!("DOCX does not use the Document open path"),
                InputFormat::Pptx => SourceFormat::Pptx,
            }),
            font_provider: Some(font_provider),
            ..OpenOptions::default()
        },
    )?)
}

fn select_pages(document: &Document, pages: &PageSpec) -> Result<Vec<usize>> {
    let selected = pages.select(document.info().page_count);
    if selected.is_empty() {
        anyhow::bail!("page out of range");
    }
    Ok(selected)
}

#[allow(clippy::too_many_arguments)]
fn convert_to_pdf(
    file: &Path,
    from: InputFormat,
    output: &Path,
    relative: &Path,
    stem: &str,
    pages: &PageSpec,
    force: bool,
    stats: &mut Stats,
) -> Result<usize> {
    let mut reader = open_document(file, from)?;
    let selected = select_pages(&reader, pages)?;
    let index_map = output_index_map(&selected);
    let source_outline = reader.info().outline.clone();
    let mut metadata = reader.metadata().clone();
    metadata.title = Some(stem.to_owned());
    metadata.creator = Some("OFDBox".to_owned());
    let mut fixed = FixedDocument {
        metadata,
        ..FixedDocument::default()
    };
    for index in &selected {
        let page = reader.page(*index)?;
        record_diagnostics(stats, &page);
        fixed.pages.push((*page).clone());
    }
    // Prefer the source outline; fall back to per-page bookmarks when it is missing or out of range.
    fixed.outline = remap_outline(&source_outline, &index_map);
    if fixed.outline.is_empty() {
        fixed.outline = selected
            .iter()
            .enumerate()
            .map(|(output_index, index)| OutlineItem {
                title: format!("Page {}", index + 1),
                destination: Destination {
                    page: output_index,
                    point: Point::new(0.0, 0.0),
                },
                children: Vec::new(),
            })
            .collect();
    }
    let bytes = ofdbox_folio::pdf::write_fixed(&fixed, &ofdbox_folio::pdf::PdfOptions::default())?;
    let path = target_path(output, relative, stem, "pdf", force);
    fs::write(&path, bytes).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(selected.len())
}

/// Source page index -> exported page index.
fn output_index_map(selected: &[usize]) -> HashMap<usize, usize> {
    selected
        .iter()
        .enumerate()
        .map(|(output, source)| (*source, output))
        .collect()
}

/// Remap the outline to exported pages; entries outside the range keep their children.
fn remap_outline(items: &[OutlineItem], map: &HashMap<usize, usize>) -> Vec<OutlineItem> {
    let mut output = Vec::new();
    for item in items {
        let children = remap_outline(&item.children, map);
        match map.get(&item.destination.page) {
            Some(page) => output.push(OutlineItem {
                title: item.title.clone(),
                destination: Destination {
                    page: *page,
                    point: item.destination.point,
                },
                children,
            }),
            None => output.extend(children),
        }
    }
    output
}

#[allow(clippy::too_many_arguments)]
fn convert_to_png(
    file: &Path,
    from: InputFormat,
    output: &Path,
    relative: &Path,
    stem: &str,
    pages: &PageSpec,
    dpi: f64,
    force: bool,
    stats: &mut Stats,
) -> Result<usize> {
    let mut reader = open_document(file, from)?;
    let selected = select_pages(&reader, pages)?;
    let mut renderer = CpuRenderer::new(RenderOptions::default());
    for index in &selected {
        let page = reader.page(*index)?;
        record_diagnostics(stats, &page);
        let target = png_path(output, relative, stem, index + 1, selected.len() > 1, force);
        render_png(&mut renderer, &page, &target, dpi)?;
        record_render_diagnostics(stats, file, *index, renderer.take_report());
    }
    Ok(selected.len())
}

#[allow(clippy::too_many_arguments)]
fn convert_to_ofd(
    file: &Path,
    from: InputFormat,
    output: &Path,
    relative: &Path,
    stem: &str,
    pages: &PageSpec,
    vector: bool,
    force: bool,
    stats: &mut Stats,
) -> Result<usize> {
    let mut reader = open_document(file, from)?;
    let selected = select_pages(&reader, pages)?;
    let index_map = output_index_map(&selected);
    let source_outline = reader.info().outline.clone();
    let mut metadata = reader.metadata().clone();
    metadata.title = Some(stem.to_owned());
    metadata.creator = Some("OFDBox".to_owned());
    let mut fixed = FixedDocument {
        metadata,
        outline: remap_outline(&source_outline, &index_map),
        ..FixedDocument::default()
    };
    let mut renderer = CpuRenderer::new(RenderOptions::default());
    for index in &selected {
        let page = reader.page(*index)?;
        record_diagnostics(stats, &page);
        if vector {
            fixed.pages.push((*page).clone());
        } else {
            fixed.pages.push(rasterize_page(&mut renderer, &page)?);
            record_render_diagnostics(stats, file, *index, renderer.take_report());
        }
    }
    let bytes =
        ofdbox_folio::ofd::write_fixed(&fixed, &ofdbox_folio::ofd::OfdWriteOptions::default())?;
    let path = target_path(output, relative, stem, "ofd", force);
    fs::write(&path, bytes).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(selected.len())
}

fn rasterize_page(renderer: &mut CpuRenderer, page: &Page) -> Result<Page> {
    let size = page.display_size();
    let mut target = RasterTarget::from_size(size, 144.0)?;
    renderer.render_page(page, &mut target)?;
    let png = encode_png(&target)?;
    let mut store = ResourceStore::new();
    let id = store.add_image(ImageAsset::new(
        ImageFormat::Png,
        Arc::from(png),
        u32::from(target.width()),
        u32::from(target.height()),
    ));
    let image = store
        .image(id)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("failed to create page image"))?;
    let element = ImageElement {
        image,
        rect: Rect::default(),
        transform: Matrix::scale(
            size.width / f64::from(target.width()),
            size.height / f64::from(target.height()),
        ),
        alpha: 1.0,
    };
    let scene = Scene {
        size,
        root: Group {
            children: vec![ofdbox_folio::ir::Element::Image(element)],
            ..Group::default()
        },
        diagnostics: Vec::new(),
    };
    Ok(Page::new(page.info.clone(), scene))
}

fn render_png(renderer: &mut CpuRenderer, page: &Page, path: &Path, dpi: f64) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut target = RasterTarget::from_size(page.display_size(), dpi)?;
    renderer.render_page(page, &mut target)?;
    let png = encode_png(&target)?;
    fs::write(path, png).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(())
}

fn encode_png(target: &RasterTarget) -> Result<Vec<u8>> {
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(
            &mut png,
            u32::from(target.width()),
            u32::from(target.height()),
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(target.data())?;
    }
    Ok(png)
}

fn record_diagnostics(stats: &mut Stats, page: &Page) {
    for diagnostic in &page.content.diagnostics {
        // `OFDBOX_CLI_DIAG=1` prints the messages, which name the font or object at fault.
        if std::env::var_os("OFDBOX_CLI_DIAG").is_some() {
            eprintln!("[diag] {:?}: {}", diagnostic.code, diagnostic.message);
        }
        let name = format!("{:?}", diagnostic.code);
        *stats.diagnostics.entry(name).or_insert(0) += 1;
    }
}

/// Record renderer diagnostics: count them in the summary and keep a per-file, per-page detail.
fn record_render_diagnostics(stats: &mut Stats, file: &Path, page: usize, report: Report) {
    for diagnostic in report.diagnostics {
        let name = format!("{:?}", diagnostic.code);
        *stats.diagnostics.entry(name).or_insert(0) += 1;
        stats.render_notes.push(format!(
            "{} page {}: {}",
            file.display(),
            page + 1,
            diagnostic.message
        ));
    }
}

fn png_path(
    output: &Path,
    relative: &Path,
    stem: &str,
    page: usize,
    multi: bool,
    force: bool,
) -> PathBuf {
    let name = if multi {
        format!("page_{page:04}.png")
    } else {
        "page.png".to_owned()
    };
    let dir = output.join(relative).join(stem);
    let _ = fs::create_dir_all(&dir);
    let path = dir.join(name);
    if force || !path.exists() {
        path
    } else {
        dir.join(format!("page_{page:04}_{}.png", suffix()))
    }
}

fn target_path(
    output: &Path,
    relative: &Path,
    stem: &str,
    extension: &str,
    force: bool,
) -> PathBuf {
    let path = output.join(relative).join(format!("{stem}.{extension}"));
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if force || !path.exists() {
        return path;
    }
    output.join(format!("{stem}_{}.{extension}", suffix()))
}

fn suffix() -> String {
    format!("{}", std::process::id() % 10000)
}

fn unique_stem(path: &Path, used: &mut HashSet<String>) -> String {
    let base = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("document");
    let base = base
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>()
        // A name that ends in a dot or a space is legal on other systems and impossible on
        // Windows: the path is silently "not found". Titles like "...普法讲师团的..." hit this.
        .trim_matches(|character| matches!(character, '_' | '.' | ' '))
        .to_owned();
    // A long document title becomes a long path, and Windows refuses one past 260 characters:
    // a government notice with a full committee name in it could not be written at all. Keep a
    // hash of the original so two titles that only differ at the end stay distinct.
    const MAX_STEM: usize = 64;
    let base = if base.chars().count() > MAX_STEM {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in base.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        let keep: String = base.chars().take(MAX_STEM - 9).collect();
        format!("{keep}-{:08x}", hash as u32)
    } else {
        base
    };
    let mut candidate = if base.is_empty() {
        "document".to_owned()
    } else if is_reserved_device_name(&base) {
        // CON, NUL, COM1 and friends name devices, and a file cannot use them.
        format!("{base}_")
    } else {
        base
    };
    let mut index = 1;
    while !used.insert(candidate.to_lowercase()) {
        index += 1;
        candidate = format!("{}_{index}", candidate);
    }
    candidate
}

/// Whether the name is one of the reserved device names Windows refuses to use for a file.
fn is_reserved_device_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or("");
    matches!(stem, "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn collect_files(
    root: &Path,
    dir: &Path,
    from: Option<InputFormat>,
    no_recursive: bool,
    output: &mut Vec<(PathBuf, PathBuf)>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if !no_recursive {
                collect_files(root, &path, from, no_recursive, output);
            }
            continue;
        }
        let matches = match from {
            Some(InputFormat::Ofd) => extension(&path) == "ofd",
            Some(InputFormat::Pdf) => extension(&path) == "pdf",
            Some(InputFormat::Docx) => extension(&path) == "docx",
            Some(InputFormat::Pptx) => extension(&path) == "pptx",
            None => matches!(extension(&path).as_str(), "ofd" | "pdf" | "docx" | "pptx"),
        };
        if matches {
            let relative = path
                .strip_prefix(root)
                .ok()
                .and_then(|value| value.parent())
                .map(Path::to_path_buf)
                .unwrap_or_default();
            output.push((path, relative));
        }
    }
}

struct PageSpec {
    ranges: Vec<(usize, Option<usize>)>,
}

impl PageSpec {
    fn parse(value: &str) -> Result<Self> {
        let mut ranges = Vec::new();
        for part in value.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let (start, end) = match part.split_once('-') {
                Some((start, end)) => {
                    let start = start.trim().parse::<usize>()?;
                    let end = if end.trim().is_empty() {
                        None
                    } else {
                        Some(end.trim().parse::<usize>()?)
                    };
                    (start, end)
                }
                None => (part.parse::<usize>()?, Some(part.parse::<usize>()?)),
            };
            if start == 0 || end.is_some_and(|end| end < start) {
                anyhow::bail!("invalid page: {part}");
            }
            ranges.push((start, end));
        }
        if ranges.is_empty() {
            anyhow::bail!("page range must not be empty");
        }
        Ok(Self { ranges })
    }

    fn select(&self, total: usize) -> Vec<usize> {
        let mut selected = Vec::new();
        for index in 1..=total {
            if self
                .ranges
                .iter()
                .any(|(start, end)| index >= *start && end.is_none_or(|end| index <= end))
            {
                selected.push(index - 1);
            }
        }
        selected
    }
}
