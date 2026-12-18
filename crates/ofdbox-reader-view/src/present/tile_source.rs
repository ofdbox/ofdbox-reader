//! Display-core wrapper that serves tiles by URL.
//!
//! The desktop puts [`TileSource`] in an `Arc<Mutex<_>>` and serves
//! `ofdbox://tile/{page}/{dpi}/{col}/{row}.png?g={generation}` from the wry protocol callback;
//! the web build can also use it as an on-demand rasterize + cache entry point.

use std::collections::HashMap;
use std::sync::Arc;

use ofdbox_folio::ir::{CompactLevel, TextPosition};
use ofdbox_folio::render::PixelRect;

use crate::cache::{DEFAULT_TILE_BUDGET_BYTES, TileCache};
use crate::compose::encode_png;
use crate::core::{ViewCore, ViewError};
use crate::frame::{DirtyRect, merge_dirty};
use crate::present::RenderedFrame;
use crate::raster::{CpuRasterizer, RasterError, Rasterizer, TileImage, TileView};
use crate::tiles::TileKey;

/// Tile service error.
#[derive(Debug, thiserror::Error)]
pub enum TileSourceError {
    /// View/document error.
    #[error(transparent)]
    View(#[from] ViewError),
    /// Rasterization error.
    #[error(transparent)]
    Raster(#[from] RasterError),
    /// PNG encoding error.
    #[error("PNG encoding failed: {0}")]
    Encode(#[from] png::EncodingError),
    /// Text layer error (selection, hit testing).
    #[error(transparent)]
    Text(#[from] ofdbox_reader_core::ReaderError),
}

/// Text selected between two positions: the plain text and the rectangles to highlight.
#[derive(Clone, Debug, Default)]
pub struct SelectionResult {
    /// Selected text, line breaks included.
    pub text: String,
    /// `(page, [(x, y, width, height)])` in page millimetres.
    pub rects: Vec<(usize, Vec<[f64; 4]>)>,
}

/// Maximum number of page contents kept resident.
///
/// Image documents (scans, newspapers) can decode dozens of MB per page while only 1-2 pages
/// are visible; beyond this limit parsed pages are released instead of keeping the book in RAM.
const MAX_RESIDENT_PAGES: usize = 3;

/// Budget for encoded PNG tiles: several screens of a page at high DPI.
const PNG_CACHE_BUDGET: usize = 8 * 1024 * 1024;

/// Display core + raster backend + tile cache.
pub struct TileSource {
    core: ViewCore,
    rasterizer: Box<dyn Rasterizer>,
    /// CPU thumbnail backend (thumbnails always use CPU, sparing GPU resources).
    cpu_thumbnail: CpuRasterizer,
    cache: TileCache,
    /// Recently requested pages (used to bound resident page contents).
    recent_pages: Vec<u32>,
    /// Encoded PNG tiles, so a repeated request does not re-encode.
    ///
    /// Tile responses are served without a cache header, so the WebView keeps no copy and a
    /// scroll back depends on this one.
    png_cache: HashMap<(TileKey, u64), Vec<u8>>,
    /// Bytes held in png_cache; cleared as a whole when it outgrows the budget.
    png_bytes: usize,
}

impl Default for TileSource {
    fn default() -> Self {
        Self::new(DEFAULT_TILE_BUDGET_BYTES)
    }
}

impl TileSource {
    /// Create with the vello_cpu backend.
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            core: ViewCore::new(),
            rasterizer: Box::new(CpuRasterizer::new()),
            cpu_thumbnail: CpuRasterizer::new(),
            cache: TileCache::new(budget_bytes),
            recent_pages: Vec::new(),
            png_cache: HashMap::new(),
            png_bytes: 0,
        }
    }

    /// Create with the wgpu backend (desktop/WebGPU).
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    pub fn with_wgpu(budget_bytes: usize) -> Result<Self, TileSourceError> {
        let rasterizer = crate::raster::wgpu::WgpuRasterizer::new()?;
        Ok(Self {
            core: ViewCore::new(),
            rasterizer: Box::new(rasterizer),
            cpu_thumbnail: CpuRasterizer::new(),
            cache: TileCache::new(budget_bytes),
            recent_pages: Vec::new(),
            png_cache: HashMap::new(),
            png_bytes: 0,
        })
    }

    /// Drop everything derived from the current document: tiles, resident pages and the
    /// decoded-image/glyph caches the raster backend keeps.
    fn reset_caches(&mut self) {
        self.cache.clear();
        self.recent_pages.clear();
        self.rasterizer.reset();
        self.cpu_thumbnail = CpuRasterizer::new();
    }

    /// Record a page as used; releases parsed pages when residency exceeds the limit.
    fn touch_page(&mut self, page: u32) {
        if self.recent_pages.contains(&page) {
            return;
        }
        if self.recent_pages.len() >= MAX_RESIDENT_PAGES {
            self.core.session_mut().clear_page_cache();
            self.recent_pages.clear();
        }
        self.recent_pages.push(page);
    }

    /// Current backend kind.
    pub fn backend(&self) -> crate::raster::BackendKind {
        self.rasterizer.backend()
    }

    /// Read-only core.
    pub fn core(&self) -> &ViewCore {
        &self.core
    }

    /// Mutable core (viewport, zoom, highlights).
    pub fn core_mut(&mut self) -> &mut ViewCore {
        &mut self.core
    }

    /// Open a document.
    pub fn open_bytes(&mut self, bytes: Vec<u8>) -> Result<usize, TileSourceError> {
        let count = self.core.open_bytes(bytes)?;
        self.reset_caches();
        Ok(count)
    }

    /// Open a document with format hints (Markdown needs an explicit format).
    pub fn open_bytes_with_hints(
        &mut self,
        bytes: Vec<u8>,
        hints: ofdbox_reader_core::OpenHints,
    ) -> Result<usize, TileSourceError> {
        let count = self.core.open_bytes_with_hints(bytes, None, hints)?;
        self.reset_caches();
        Ok(count)
    }

    /// Open a document with fonts already injected (DOCX/PPTX layout needs them up front).
    pub fn open_bytes_with_fonts(
        &mut self,
        bytes: Vec<u8>,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) -> Result<usize, TileSourceError> {
        let count = self.core.open_bytes_with_fonts(bytes, fonts, fallback)?;
        self.reset_caches();
        Ok(count)
    }

    /// Open a document with explicit format hints and injected fonts.
    ///
    /// Markdown has no content signature, so a host without a filesystem passes the format
    /// here together with the local faces its layout needs. `password` unlocks encrypted
    /// documents; pass `None` for unencrypted ones.
    pub fn open_bytes_with_hints_and_fonts(
        &mut self,
        bytes: Vec<u8>,
        password: Option<&str>,
        hints: ofdbox_reader_core::OpenHints,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) -> Result<usize, TileSourceError> {
        let count = self
            .core
            .open_bytes_with_hints_and_fonts(bytes, password, hints, fonts, fallback)?;
        self.reset_caches();
        Ok(count)
    }

    /// Current cache.
    pub fn cache(&self) -> &TileCache {
        &self.cache
    }

    /// Mutable cache (for frame composition).
    pub fn cache_mut(&mut self) -> &mut TileCache {
        &mut self.cache
    }

    /// Invalidate content (font injection etc.).
    pub fn invalidate(&mut self) {
        self.core.invalidate();
        self.reset_caches();
    }

    /// Set the content generation; the desktop uses it to give each document its own tile URL space.
    pub fn set_generation(&mut self, generation: u64) {
        self.core.set_generation(generation);
    }

    /// Set the scene compaction level used for rendering and drop rendered tiles.
    ///
    /// Compaction only affects render copies; text selection, search and export
    /// keep using the original scene.
    pub fn set_compact_level(&mut self, level: CompactLevel) {
        if self.core.compact_level() == level {
            return;
        }
        self.core.set_compact_level(level);
        self.cache.clear();
    }

    /// Build one page and report whether it is missing fonts.
    ///
    /// wasm has no system-font fallback (system resolution is disabled there),
    /// so the web build uses this to prompt for local fonts.
    pub fn page_needs_fonts(&mut self, page: usize) -> bool {
        let Ok(page) = self.core.page(page) else {
            return false;
        };
        page.content.diagnostics.iter().any(|diagnostic| {
            matches!(
                diagnostic.code,
                ofdbox_folio::ir::DiagnosticCode::Font
                    | ofdbox_folio::ir::DiagnosticCode::MissingFont
            )
        })
    }

    /// Search one page (streaming search scans page by page).
    pub fn search_page(
        &mut self,
        page: usize,
        query: &str,
    ) -> Result<Vec<ofdbox_reader_core::SearchHitInfo>, TileSourceError> {
        Ok(self.core.session_mut().search_page(page, query)?)
    }

    /// Hit test in page millimetre coordinates (text selection).
    pub fn hit_test(
        &mut self,
        page: usize,
        x: f64,
        y: f64,
    ) -> Result<Option<TextPosition>, TileSourceError> {
        Ok(self.core.hit_test(page, x, y)?)
    }

    /// Text and highlight rectangles (mm) between two text positions.
    pub fn selection(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<SelectionResult, TileSourceError> {
        let text = self
            .core
            .session_mut()
            .selection_text_between(anchor, focus)?;
        let pages = self
            .core
            .session_mut()
            .selection_rects_between(anchor, focus)?;
        Ok(SelectionResult {
            text,
            rects: pages
                .into_iter()
                .map(|(page, rects)| {
                    (
                        page,
                        rects
                            .into_iter()
                            .map(|rect| [rect.x, rect.y, rect.width, rect.height])
                            .collect(),
                    )
                })
                .collect(),
        })
    }

    /// Build a frame: rasterize missing planned tiles and add the new areas to the dirty set.
    pub fn plan_frame(&mut self) -> Result<RenderedFrame, TileSourceError> {
        let mut plan = self.core.plan();
        let mut tiles = Vec::with_capacity(plan.placements.len());
        let mut missing_dirty = Vec::new();
        for placement in &plan.placements {
            let tile = match self.cache.get(placement.key) {
                Some(tile) => tile,
                None => {
                    let Some(view) = self.core.tile_view(placement.key) else {
                        continue;
                    };
                    self.touch_page(placement.key.page);
                    let scene = self.core.scene(placement.key.page as usize)?;
                    let image = Arc::new(self.rasterizer.rasterize_scene(&scene, &view)?);
                    self.cache.insert(placement.key, Arc::clone(&image));
                    if let Some(rect) =
                        DirtyRect::new(placement.x, placement.y, placement.width, placement.height)
                    {
                        missing_dirty.push(rect);
                    }
                    image
                }
            };
            tiles.push((*placement, tile));
        }
        if !missing_dirty.is_empty() {
            let mut dirty = std::mem::take(&mut plan.dirty);
            dirty.extend(missing_dirty);
            plan.dirty = merge_dirty(dirty, plan.viewport_px);
        }
        Ok(RenderedFrame { plan, tiles })
    }

    /// RGBA of one tile; returns `None` when `generation` does not match (content is stale).
    ///
    /// This is the encoded-free sibling of [`Self::tile_png`]: a host that uploads pixels
    /// directly (the wasm presenter and any caller that owns its own transport) skips the
    /// PNG step and reads `TileImage::data`.
    pub fn tile_rgba(
        &mut self,
        key: TileKey,
        generation: u64,
    ) -> Result<Option<Arc<TileImage>>, TileSourceError> {
        if generation != self.core.generation() {
            return Ok(None);
        }
        if let Some(image) = self.cache.get(key) {
            return Ok(Some(image));
        }
        let Some(view) = self.core.tile_view(key) else {
            return Ok(None);
        };
        self.touch_page(key.page);
        let scene = self.core.scene(key.page as usize)?;
        let image = Arc::new(self.rasterizer.rasterize_scene(&scene, &view)?);
        self.cache.insert(key, Arc::clone(&image));
        Ok(Some(image))
    }

    /// PNG of one tile; returns `None` when `generation` does not match (content is stale).
    pub fn tile_png(
        &mut self,
        key: TileKey,
        generation: u64,
    ) -> Result<Option<Vec<u8>>, TileSourceError> {
        if let Some(bytes) = self.png_cache.get(&(key, generation)) {
            return Ok(Some(bytes.clone()));
        }
        let Some(image) = self.tile_rgba(key, generation)? else {
            return Ok(None);
        };
        let png = encode_png(&image)?;
        // Keep small tiles only: a huge one would evict the whole cache for a single entry.
        if png.len() <= PNG_CACHE_BUDGET / 4 {
            if self.png_bytes + png.len() > PNG_CACHE_BUDGET {
                self.png_cache.clear();
                self.png_bytes = 0;
            }
            self.png_bytes += png.len();
            self.png_cache.insert((key, generation), png.clone());
        }
        Ok(Some(png))
    }

    /// PNGs of several tiles, rendered with one scene traversal (union + crop).
    ///
    /// Cached tiles are skipped. Batches are split so a single union bitmap stays
    /// within [`MAX_UNION_PIXELS`].
    pub fn tile_png_batch(
        &mut self,
        keys: &[TileKey],
        generation: u64,
    ) -> Result<Vec<(TileKey, Vec<u8>)>, TileSourceError> {
        if generation != self.core.generation() {
            return Ok(Vec::new());
        }
        let mut output = Vec::new();
        let mut groups: HashMap<(u32, u32), Vec<(TileKey, TileView)>> = HashMap::new();
        for key in keys {
            if self.cache.get(*key).is_some() {
                continue;
            }
            let Some(view) = self.core.tile_view(*key) else {
                continue;
            };
            groups
                .entry((key.page, key.dpi))
                .or_default()
                .push((*key, view));
        }
        for ((page, _dpi), mut group) in groups {
            group.sort_by_key(|(key, _)| (key.row, key.col));
            let mut chunk: Vec<(TileKey, TileView)> = Vec::new();
            let mut flushed = false;
            for entry in group {
                if !chunk.is_empty() {
                    let bounds = union_bounds(
                        chunk
                            .iter()
                            .map(|(_, view)| view)
                            .chain(std::iter::once(&entry.1)),
                    );
                    if union_area(bounds) > MAX_UNION_PIXELS {
                        self.render_union_chunk(page, &chunk, &mut output)?;
                        chunk.clear();
                        flushed = true;
                    }
                }
                chunk.push(entry);
            }
            if !chunk.is_empty() {
                self.render_union_chunk(page, &chunk, &mut output)?;
            }
            let _ = flushed;
        }
        Ok(output)
    }

    /// Render one union rectangle and crop the requested tiles out of it.
    fn render_union_chunk(
        &mut self,
        page: u32,
        chunk: &[(TileKey, TileView)],
        output: &mut Vec<(TileKey, Vec<u8>)>,
    ) -> Result<(), TileSourceError> {
        let (x0, y0, x1, y1) = union_bounds(chunk.iter().map(|(_, view)| view));
        let rect = PixelRect::new(
            x0.max(0.0).floor() as u32,
            y0.max(0.0).floor() as u32,
            (x1 - x0).ceil().max(1.0) as u32,
            (y1 - y0).ceil().max(1.0) as u32,
        );
        let dpi = chunk[0].1.dpi;
        self.touch_page(page);
        let scene = self.core.scene(page as usize)?;
        let union = self.rasterizer.rasterize_union(&scene, dpi, rect)?;
        for (key, view) in chunk {
            let x = (view.origin_px.0 - f64::from(rect.x)).round().max(0.0) as u32;
            let y = (view.origin_px.1 - f64::from(rect.y)).round().max(0.0) as u32;
            let Some(crop) = union.crop(PixelRect::new(x, y, view.size_px.0, view.size_px.1))
            else {
                continue;
            };
            let image = Arc::new(crop);
            self.cache.insert(*key, Arc::clone(&image));
            output.push((*key, encode_png(&image)?));
        }
        Ok(())
    }

    /// PNG of one tile, prefetching the surrounding band in the same traversal.
    pub fn tile_png_band(
        &mut self,
        key: TileKey,
        generation: u64,
        radius: u32,
    ) -> Result<Option<Vec<u8>>, TileSourceError> {
        if generation != self.core.generation() {
            return Ok(None);
        }
        if let Some(image) = self.cache.get(key) {
            return Ok(Some(encode_png(&image)?));
        }
        let mut keys = Vec::new();
        let row_end = key.row.saturating_add(radius);
        let col_end = key.col.saturating_add(radius);
        for row in key.row.saturating_sub(radius)..=row_end {
            for col in key.col.saturating_sub(radius)..=col_end {
                let band_key = TileKey { col, row, ..key };
                if self.core.tile_view(band_key).is_some() {
                    keys.push(band_key);
                }
            }
        }
        self.tile_png_batch(&keys, generation)?;
        self.cache
            .get(key)
            .map(|image| encode_png(&image))
            .transpose()
            .map_err(TileSourceError::from)
    }

    /// Render a whole page to a bitmap.
    ///
    /// At low zoom the web build renders the whole page with one scene traversal, which is
    /// several times faster than per-tile work; tiles are only used when the page is too large.
    pub fn render_page(&mut self, page: usize, dpi: f64) -> Result<TileImage, TileSourceError> {
        self.touch_page(page as u32);
        let scene = self.core.scene(page)?;
        Ok(self.cpu_thumbnail.rasterize_scene_page(&scene, dpi)?)
    }

    /// Render a thumbnail (not stored in the tile cache).
    pub fn thumbnail(
        &mut self,
        page: usize,
        max_dimension: u32,
    ) -> Result<TileImage, TileSourceError> {
        self.touch_page(page as u32);
        let scene = self.core.scene(page)?;
        Ok(self
            .cpu_thumbnail
            .rasterize_scene_thumbnail(&scene, max_dimension)?)
    }
}

/// Upper bound for one union bitmap; larger batches are split.
const MAX_UNION_PIXELS: u64 = 4 * 1024 * 1024;

/// Bounding box of the given tile views in whole-page device pixels.
fn union_bounds<'a>(views: impl Iterator<Item = &'a TileView>) -> (f64, f64, f64, f64) {
    let mut x0 = f64::INFINITY;
    let mut y0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for view in views {
        x0 = x0.min(view.origin_px.0);
        y0 = y0.min(view.origin_px.1);
        x1 = x1.max(view.origin_px.0 + f64::from(view.size_px.0));
        y1 = y1.max(view.origin_px.1 + f64::from(view.size_px.1));
    }
    (x0, y0, x1, y1)
}

fn union_area(bounds: (f64, f64, f64, f64)) -> u64 {
    let width = (bounds.2 - bounds.0).ceil().max(0.0);
    let height = (bounds.3 - bounds.1).ceil().max(0.0);
    (width * height) as u64
}

/// Default tile URL prefix (custom protocol form).
pub const DEFAULT_TILE_BASE: &str = "ofdbox://tile";

/// Build a tile URL (desktop custom protocol).
pub fn tile_uri(key: &TileKey, generation: u64) -> String {
    tile_uri_at(DEFAULT_TILE_BASE, key, generation)
}

/// Build a tile URL with the given prefix.
///
/// The prefix is platform specific: webviews must use `http://ofdbox.localhost/tile` because
/// wry on Windows only intercepts custom protocols rewritten as `http(s)://<scheme>.localhost`;
/// a raw `ofdbox://tile/...` request never reaches the callback. macOS/Linux support native
/// custom protocols, so [`DEFAULT_TILE_BASE`] works there.
pub fn tile_uri_at(base: &str, key: &TileKey, generation: u64) -> String {
    format!(
        "{}/{}/{}/{}/{}.png?g={}",
        base.trim_end_matches('/'),
        key.page,
        key.dpi,
        key.col,
        key.row,
        generation
    )
}

/// Parse a tile URL; returns `None` for invalid input.
///
/// Accepts three forms: `ofdbox://tile/...` (macOS/Linux and tests),
/// `http://ofdbox.localhost/tile/...` (the real address inside Windows webviews) and
/// `ofdbox://localhost/tile/...` (what wry passes to the callback after rewriting).
pub fn parse_tile_uri(uri: &str) -> Option<(TileKey, u64)> {
    let rest = uri
        .strip_prefix("ofdbox://")
        .or_else(|| uri.strip_prefix("http://ofdbox.localhost/"))
        .or_else(|| uri.strip_prefix("https://ofdbox.localhost/"))?;
    // Windows custom protocols carry a `localhost` host name; strip it here.
    let rest = rest.strip_prefix("localhost/").unwrap_or(rest);
    let rest = rest.strip_prefix("tile/")?;
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let path = path.split('#').next()?;
    let mut parts = path.split('/');
    let page = parts.next()?.parse().ok()?;
    let dpi = parts.next()?.parse().ok()?;
    let col = parts.next()?.parse().ok()?;
    let row_file = parts.next()?;
    let row = row_file
        .strip_suffix(".png")
        .unwrap_or(row_file)
        .parse()
        .ok()?;
    let generation = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("g="))
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    Some((TileKey::new(page, dpi, col, row), generation))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_uri_round_trip() {
        let key = TileKey::new(3, 192, 2, 1);
        let uri = tile_uri(&key, 7);
        assert_eq!(uri, "ofdbox://tile/3/192/2/1.png?g=7");
        let (parsed, generation) = parse_tile_uri(&uri).expect("parse");
        assert_eq!(parsed, key);
        assert_eq!(generation, 7);
    }

    #[test]
    fn parse_accepts_webview_host_forms() {
        let key = TileKey::new(3, 192, 2, 1);
        // The address actually requested inside Windows webviews.
        assert_eq!(
            parse_tile_uri("http://ofdbox.localhost/tile/3/192/2/1.png?g=7"),
            Some((key, 7))
        );
        // What wry passes to the custom protocol callback.
        assert_eq!(
            parse_tile_uri("ofdbox://localhost/tile/3/192/2/1.png?g=7"),
            Some((key, 7))
        );
        // Platform-independent default prefix.
        assert_eq!(
            parse_tile_uri("ofdbox://tile/3/192/2/1.png?g=7"),
            Some((key, 7))
        );
    }

    #[test]
    fn tile_uri_at_uses_the_given_base() {
        let key = TileKey::new(0, 96, 1, 2);
        assert_eq!(
            tile_uri_at("http://ofdbox.localhost/tile/", &key, 4),
            "http://ofdbox.localhost/tile/0/96/1/2.png?g=4"
        );
        assert_eq!(tile_uri(&key, 4), "ofdbox://tile/0/96/1/2.png?g=4");
    }

    #[test]
    fn parse_rejects_unknown_scheme() {
        assert!(parse_tile_uri("https://example.com/tile/0/96/0/0.png").is_none());
        assert!(parse_tile_uri("ofdbox://tile/bad").is_none());
        assert!(parse_tile_uri("ofdbox://localhost/other/0/96/0/0.png").is_none());
    }

    #[test]
    fn generation_mismatch_returns_none() {
        let mut source = TileSource::new(1 << 20);
        // No document is open, so page sizes are empty; generation=0 but tile_view returns None.
        assert!(
            source
                .tile_png(TileKey::new(0, 96, 0, 0), 0)
                .ok()
                .flatten()
                .is_none()
        );
        assert!(
            source
                .tile_png(TileKey::new(0, 96, 0, 0), 1)
                .ok()
                .flatten()
                .is_none()
        );
    }
}
