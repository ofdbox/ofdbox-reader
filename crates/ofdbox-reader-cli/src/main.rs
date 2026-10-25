mod font;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use font::SystemFonts;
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
    about = "OFD / PDF / DOCX / PNG 批量转换工具"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 批量转换文件或目录。
    Convert(ConvertArgs),
}

#[derive(Clone, Copy, ValueEnum)]
enum InputFormat {
    Ofd,
    Pdf,
    /// Word 文档：先读成 Flow IR，再排版，最后写出目标格式。
    Docx,
}

#[derive(Clone, Copy, ValueEnum)]
enum OutputFormat {
    Ofd,
    Pdf,
    Png,
    /// DOCX 归一化：DOCX → Flow IR → DOCX（只支持 DOCX 输入）。
    Docx,
}

#[derive(Parser)]
struct ConvertArgs {
    /// 输入文件或目录，可重复。
    #[arg(required = true)]
    inputs: Vec<PathBuf>,

    /// 目标格式。
    #[arg(short = 't', long, value_enum)]
    to: OutputFormat,

    /// 输入格式；不填时按扩展名识别。
    #[arg(short = 'f', long, value_enum)]
    from: Option<InputFormat>,

    /// 输出目录。
    #[arg(short = 'o', long, default_value = "converted")]
    output: PathBuf,

    /// 页码，例如 1-3,5；默认全部。
    #[arg(long, default_value = "1-")]
    pages: String,

    /// PNG 渲染 DPI。
    #[arg(long, default_value_t = 144.0)]
    dpi: f64,

    /// PDF 转 OFD 时保留矢量内容；默认按 144 DPI 栅格化（DOCX 输入不适用）。
    #[arg(long)]
    vector: bool,

    /// 已存在文件直接覆盖；默认自动改名。
    #[arg(long)]
    force: bool,

    /// 不递归子目录。
    #[arg(long)]
    no_recursive: bool,

    /// 只输出错误和汇总。
    #[arg(long)]
    quiet: bool,

    /// 将汇总和失败明细写入文件。
    #[arg(long)]
    report: Option<PathBuf>,
}

struct Stats {
    docs: usize,
    pages: usize,
    failed: usize,
    skipped: Vec<String>,
    diagnostics: BTreeMap<String, usize>,
    /// 渲染期诊断明细，写进 `--report`，例如跳过的图片与降级的蒙版。
    render_notes: Vec<String>,
    /// DOCX 读入与排版诊断明细，写进 `--report`。
    layout_notes: Vec<String>,
    /// 族名 → 实际字体文件，写进 `--report`。
    fonts: BTreeMap<String, String>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("错误: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let Cli {
        command: Command::Convert(args),
    } = Cli::parse();
    if !(args.dpi.is_finite() && args.dpi > 0.0) {
        anyhow::bail!("--dpi 必须是正数");
    }
    let pages = PageSpec::parse(&args.pages)?;
    fs::create_dir_all(&args.output)
        .with_context(|| format!("无法创建输出目录 {}", args.output.display()))?;
    let mut files = Vec::new();
    for input in &args.inputs {
        if input.is_file() {
            files.push((input.clone(), PathBuf::new()));
        } else if input.is_dir() {
            collect_files(input, input, args.from, args.no_recursive, &mut files);
        } else {
            anyhow::bail!("输入不存在: {}", input.display());
        }
    }
    files.sort();
    files.dedup();
    if files.is_empty() {
        anyhow::bail!("没有找到可转换的输入文件");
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
                _ => {
                    stats
                        .skipped
                        .push(format!("{}: 无法识别格式", file.display()));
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
                        "块"
                    } else {
                        "页"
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
        "完成: 文档={} 页={} 失败={} 跳过={} 耗时={elapsed:.2}s 文档/s={:.2} 页/s={:.2}",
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
            "诊断: {}",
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
        fs::write(&report, text).with_context(|| format!("无法写报告 {}", report.display()))?;
    }
    if stats.failed > 0 {
        std::process::exit(1);
    }
    Ok(())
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
            anyhow::bail!("只有 DOCX 输入能写出 DOCX");
        }
        return normalize_docx(file, output, relative, stem, force, stats);
    }
    if matches!(from, InputFormat::Docx) {
        return convert_docx(file, to, output, relative, stem, pages, dpi, force, stats);
    }
    match (from, to) {
        (InputFormat::Ofd, OutputFormat::Pdf) => {
            convert_to_pdf(file, output, relative, stem, pages, force, stats)
        }
        (InputFormat::Ofd, OutputFormat::Png) | (InputFormat::Pdf, OutputFormat::Png) => {
            convert_to_png(file, from, output, relative, stem, pages, dpi, force, stats)
        }
        (InputFormat::Pdf, OutputFormat::Ofd) => {
            convert_pdf_to_ofd(file, output, relative, stem, pages, vector, force, stats)
        }
        (InputFormat::Ofd, OutputFormat::Ofd) | (InputFormat::Pdf, OutputFormat::Pdf) => {
            anyhow::bail!("输入和输出格式相同")
        }
        (InputFormat::Ofd, OutputFormat::Docx) | (InputFormat::Pdf, OutputFormat::Docx) => {
            anyhow::bail!("只有 DOCX 输入能写出 DOCX")
        }
        (InputFormat::Docx, _) => unreachable!("DOCX 在上一行提前返回"),
    }
}

/// DOCX 输入：读成 Flow IR → 排版 → 写出 OFD / PDF / PNG。
///
/// 与其它输入的区别在于版式是**算出来的**：这里先排版，再像普通文档一样导出。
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
            fs::write(&path, bytes).with_context(|| format!("无法写 {}", path.display()))?;
        }
        OutputFormat::Pdf => {
            let bytes =
                ofdbox_folio::pdf::write_fixed(&fixed, &ofdbox_folio::pdf::PdfOptions::default())?;
            let path = target_path(output, relative, stem, "pdf", force);
            fs::write(&path, bytes).with_context(|| format!("无法写 {}", path.display()))?;
        }
        OutputFormat::Png => {
            let mut renderer = CpuRenderer::new(RenderOptions::default());
            for (index, page) in fixed.pages.iter().enumerate() {
                let target = png_path(output, relative, stem, index + 1, page_count > 1, force);
                render_png(&mut renderer, page, &target, dpi)?;
                record_render_diagnostics(stats, file, index, renderer.take_report());
            }
        }
        OutputFormat::Docx => unreachable!("DOCX 输出已在 convert 入口处理"),
    }
    Ok(page_count)
}

/// DOCX 归一化：读成 Flow IR 再写回 DOCX（不排版）。
fn normalize_docx(
    file: &Path,
    output: &Path,
    relative: &Path,
    stem: &str,
    force: bool,
    stats: &mut Stats,
) -> Result<usize> {
    let flow = read_flow_path(file, &DocxReadOptions::default())
        .with_context(|| format!("无法读取 DOCX {}", file.display()))?;
    for diagnostic in &flow.report.diagnostics {
        let name = format!("{:?}", diagnostic.code);
        *stats.diagnostics.entry(name).or_insert(0) += 1;
        stats
            .layout_notes
            .push(format!("{} 读入: {}", file.display(), diagnostic.message));
    }
    let (bytes, report) = write_flow_with_report(&flow, &DocxWriteOptions::default())
        .with_context(|| format!("无法写出 DOCX {}", file.display()))?;
    for diagnostic in &report.diagnostics {
        let name = format!("{:?}", diagnostic.code);
        *stats.diagnostics.entry(name).or_insert(0) += 1;
        stats
            .layout_notes
            .push(format!("{} 写出: {}", file.display(), diagnostic.message));
    }
    let path = target_path(output, relative, stem, "docx", force);
    fs::write(&path, bytes).with_context(|| format!("无法写 {}", path.display()))?;
    Ok(flow
        .sections
        .iter()
        .map(|section| section.blocks.len())
        .sum())
}

/// 读取 DOCX 并排版成 Fixed IR，同时把两级诊断记进统计。
fn create_fixed(file: &Path, stats: &mut Stats) -> Result<FixedDocument> {
    let flow = read_flow_path(file, &DocxReadOptions::default())
        .with_context(|| format!("无法读取 DOCX {}", file.display()))?;
    for diagnostic in &flow.report.diagnostics {
        let name = format!("{:?}", diagnostic.code);
        *stats.diagnostics.entry(name).or_insert(0) += 1;
        stats
            .layout_notes
            .push(format!("{} 读入: {}", file.display(), diagnostic.message));
    }
    let mut fonts = SystemFonts::new();
    let mut fixed = layout_with(&flow, &mut fonts, LayoutOptions::default())
        .with_context(|| format!("排版失败 {}", file.display()))?;
    // 记录实际用到的字体文件：页数与断行都由它决定，报告里要能解释。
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
            .push(format!("{} 排版: {}", file.display(), diagnostic.message));
    }
    fixed.metadata.title = flow
        .metadata
        .title
        .clone()
        .or_else(|| fixed.metadata.title.clone());
    Ok(fixed)
}

/// 按页码子集裁剪排版结果；大纲跟着重映射。
fn select_fixed_pages(mut fixed: FixedDocument, pages: &PageSpec) -> Result<FixedDocument> {
    let total = fixed.pages.len();
    let selected = pages.select(total);
    if selected.is_empty() {
        anyhow::bail!("页码超出范围（共 {total} 页）");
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
    Ok(Document::open_path(
        file,
        OpenOptions {
            format: Some(match format {
                InputFormat::Ofd => SourceFormat::Ofd,
                InputFormat::Pdf => SourceFormat::Pdf,
                InputFormat::Docx => anyhow::bail!("DOCX 不走 Document 打开路径"),
            }),
            font_provider: Some(Box::new(SystemFonts::new())),
            ..OpenOptions::default()
        },
    )?)
}

fn select_pages(document: &Document, pages: &PageSpec) -> Result<Vec<usize>> {
    let selected = pages.select(document.info().page_count);
    if selected.is_empty() {
        anyhow::bail!("页码超出范围");
    }
    Ok(selected)
}

fn convert_to_pdf(
    file: &Path,
    output: &Path,
    relative: &Path,
    stem: &str,
    pages: &PageSpec,
    force: bool,
    stats: &mut Stats,
) -> Result<usize> {
    let mut reader = open_document(file, InputFormat::Ofd)?;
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
    // 优先沿用源文档大纲；源文档没有大纲（或一条都没落在导出范围内）时退回逐页书签。
    fixed.outline = remap_outline(&source_outline, &index_map);
    if fixed.outline.is_empty() {
        fixed.outline = selected
            .iter()
            .enumerate()
            .map(|(output_index, index)| OutlineItem {
                title: format!("第 {} 页", index + 1),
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
    fs::write(&path, bytes).with_context(|| format!("无法写 {}", path.display()))?;
    Ok(selected.len())
}

/// 源页索引 → 导出页索引。
fn output_index_map(selected: &[usize]) -> HashMap<usize, usize> {
    selected
        .iter()
        .enumerate()
        .map(|(output, source)| (*source, output))
        .collect()
}

/// 把大纲重映射到导出页码；页码不在导出范围内时保留其子节点。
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
fn convert_pdf_to_ofd(
    file: &Path,
    output: &Path,
    relative: &Path,
    stem: &str,
    pages: &PageSpec,
    vector: bool,
    force: bool,
    stats: &mut Stats,
) -> Result<usize> {
    let mut reader = open_document(file, InputFormat::Pdf)?;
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
    fs::write(&path, bytes).with_context(|| format!("无法写 {}", path.display()))?;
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
        .ok_or_else(|| anyhow::anyhow!("无法创建页面图像"))?;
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
    fs::write(path, png).with_context(|| format!("无法写 {}", path.display()))?;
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
        let name = format!("{:?}", diagnostic.code);
        *stats.diagnostics.entry(name).or_insert(0) += 1;
    }
}

/// 记录渲染器返回的诊断：计入汇总分类，并保留一条带文件与页码的明细。
fn record_render_diagnostics(stats: &mut Stats, file: &Path, page: usize, report: Report) {
    for diagnostic in report.diagnostics {
        let name = format!("{:?}", diagnostic.code);
        *stats.diagnostics.entry(name).or_insert(0) += 1;
        stats.render_notes.push(format!(
            "{} 第{}页: {}",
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
        .trim_matches('_')
        .to_owned();
    let mut candidate = if base.is_empty() {
        "document".to_owned()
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
            None => matches!(extension(&path).as_str(), "ofd" | "pdf" | "docx"),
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
                anyhow::bail!("页码无效: {part}");
            }
            ranges.push((start, end));
        }
        if ranges.is_empty() {
            anyhow::bail!("页码不能为空");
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
