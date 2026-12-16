//! Document session: opens OFD/PDF/DOCX, tracks the current page and renders bitmaps on demand.
//!
//! The crate is UI-framework agnostic: desktop, mobile and web all share it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use ofdbox_folio::fonts::SystemFonts;
use ofdbox_folio::ir::{
    Diagnostic, DiagnosticCode, FontError, FontProvider, FontRequest, Point, Scene, Selection, Size,
};

/// Scene compaction preset used for render-only copies.
pub use ofdbox_folio::ir::{CompactLevel, CompactOptions};

/// Maximum number of compacted page scenes kept per document.
const COMPACT_CACHE_PAGES: usize = 8;

/// Text layers kept after a scan; a layer is a few kilobytes, so a long book still fits.
const TEXT_CACHE_PAGES: usize = 2048;

/// Page rectangles and text positions, used by the UI for selection highlights.
pub use ofdbox_folio::ir::{Rect, TextPosition};

/// Document outline entry; reuses the Fixed IR definition so the UI can render the tree.
pub use ofdbox_folio::ir::OutlineItem;
/// Source format of an opened document.
pub use ofdbox_folio::ir::SourceFormat;
/// Attachment identifier and metadata.
pub use ofdbox_folio::ir::{AttachmentId, AttachmentInfo};

/// Decoded resource budgets used while a document is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReaderCacheOptions {
    /// Budget for cached page structures, in bytes. 0 disables the page cache.
    pub page_bytes: usize,
    /// Budget for the decoded-image cache of the CPU renderer, in bytes.
    pub image_bytes: usize,
}

impl Default for ReaderCacheOptions {
    fn default() -> Self {
        Self {
            page_bytes: 64 * 1024 * 1024,
            image_bytes: 64 * 1024 * 1024,
        }
    }
}

/// Hints for opening a document from bytes.
///
/// Markdown has no content signature, so it can only be opened when the format is
/// provided explicitly; `base_dir` resolves relative image paths.
#[derive(Clone, Debug, Default)]
pub struct OpenHints {
    /// Explicit source format.
    pub format: Option<SourceFormat>,
    /// Base directory for relative resources (Markdown images).
    pub base_dir: Option<PathBuf>,
}
use ofdbox_folio::render::{CpuRenderer, RasterTarget, RenderOptions, RenderPlan};
use ofdbox_folio::{Document as TextDocument, OpenOptions, ReaderOptions, SearchQuery};
use thiserror::Error;

/// Injected font bytes and optional fallback.
type InjectedFonts = (Vec<(String, Arc<[u8]>)>, Option<Arc<[u8]>>);

/// Reader error.
#[derive(Debug, Error)]
pub enum ReaderError {
    /// Document or text-layer error.
    #[error("document error: {0}")]
    Text(#[from] ofdbox_folio::Error),
    /// Page rendering failed.
    #[error("page rendering failed: {0}")]
    Render(#[from] ofdbox_folio::render::RenderError),
    /// PNG encoding failed.
    #[error("PNG encoding failed: {0}")]
    Png(String),
    /// The document has no pages.
    #[error("the document has no pages")]
    EmptyDocument,
    /// Page index out of range.
    #[error("page index out of range: {0}")]
    PageOutOfRange(usize),
    /// No document is open.
    #[error("no document is open")]
    NoDocument,
}

/// PNG render result of one page.
#[derive(Clone, Debug)]
pub struct RenderedPage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// PNG-encoded data.
    pub png: Vec<u8>,
    /// Diagnostics produced while rendering, e.g. an undecodable image or a degraded mask.
    ///
    /// They do not affect the page output; an image is only reported once, on first failure.
    pub diagnostics: Vec<Diagnostic>,
}

impl RenderedPage {
    /// Convert to a data URL usable directly in `<img src>`.
    pub fn data_url(&self) -> String {
        let mut url = String::with_capacity(32 + self.png.len() * 4 / 3);
        url.push_str("data:image/png;base64,");
        base64::engine::general_purpose::STANDARD.encode_string(&self.png, &mut url);
        url
    }
}

/// One cross-page search hit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHitInfo {
    /// Page index, 0-based.
    pub page: usize,
    /// Start text item.
    pub start_item: u32,
    /// Start character offset.
    pub start_char: u32,
    /// End text item.
    pub end_item: u32,
    /// End character offset.
    pub end_char: u32,
}

/// Thumbnail rendering options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThumbnailOptions {
    /// Maximum pixel size of the longer side.
    pub max_dimension: u32,
    /// Maximum DPI; small pages stay below it.
    pub max_dpi: f64,
}

impl Default for ThumbnailOptions {
    fn default() -> Self {
        Self {
            max_dimension: 200,
            max_dpi: 30.0,
        }
    }
}

/// Font matching and final-fallback policy.
#[derive(Clone, Debug, PartialEq)]
pub struct FontMatchPolicy {
    /// Exact alias groups, e.g. SimSun / NSimSun.
    pub alias_groups: Vec<Vec<String>>,
    /// Substring fallbacks: an unknown family may contain a known alias.
    pub substring_fallbacks: Vec<(String, Vec<String>)>,
    /// Final fallback fonts, in priority order.
    pub final_fallback: Vec<String>,
}

impl Default for FontMatchPolicy {
    fn default() -> Self {
        Self {
            alias_groups: vec![
                vec![
                    "simsun".into(),
                    "宋体".into(),
                    "新宋体".into(),
                    "nsimsun".into(),
                ],
                vec!["microsoftyahei".into(), "微软雅黑".into(), "msyh".into()],
                vec!["simhei".into(), "黑体".into()],
                vec!["kaiti".into(), "楷体".into(), "楷体gb2312".into()],
                vec!["fangsong".into(), "仿宋".into(), "仿宋gb2312".into()],
                vec!["dengxian".into(), "等线".into()],
                vec![
                    "courier".into(),
                    "couriernew".into(),
                    "couriernewpsmt".into(),
                ],
                vec![
                    "fangsong".into(),
                    "仿宋".into(),
                    "仿宋gb2312".into(),
                    "仿宋_gb2312".into(),
                ],
            ],
            substring_fallbacks: vec![
                (
                    "宋".into(),
                    vec![
                        "simsun".into(),
                        "宋体".into(),
                        "nsimsun".into(),
                        "新宋体".into(),
                    ],
                ),
                ("黑".into(), vec!["simhei".into(), "黑体".into()]),
                (
                    "楷".into(),
                    vec!["kaiti".into(), "楷体".into(), "楷体gb2312".into()],
                ),
                (
                    "仿".into(),
                    vec!["fangsong".into(), "仿宋".into(), "仿宋gb2312".into()],
                ),
            ],
            final_fallback: vec![
                "SimSun".into(),
                "宋体".into(),
                "NSimSun".into(),
                "新宋体".into(),
                "FangSong".into(),
                "仿宋".into(),
                "KaiTi".into(),
                "楷体".into(),
                "SimHei".into(),
                "黑体".into(),
                "Microsoft YaHei".into(),
                "微软雅黑".into(),
                "Noto Sans CJK SC".into(),
                "PingFang SC".into(),
            ],
        }
    }
}

impl FontMatchPolicy {
    /// Normalize a font name: lowercase and drop spaces, hyphens and underscores.
    pub fn normalize(name: &str) -> String {
        name.chars()
            .filter(|ch| !ch.is_whitespace() && *ch != '-' && *ch != '_')
            .flat_map(char::to_lowercase)
            .collect()
    }

    /// Return only exact aliases, without substring fallbacks.
    pub fn alias_keys(&self, key: &str) -> Vec<String> {
        let mut keys = vec![key.to_owned()];

        for group in &self.alias_groups {
            let normalized: Vec<String> = group.iter().map(|item| Self::normalize(item)).collect();
            if normalized.iter().any(|item| item == key) {
                keys.extend(normalized);
            }
        }

        keys
    }

    /// Candidate names for the platform font loader, including final fallbacks.
    /// Expand exact and substring aliases for one font name.
    pub fn candidate_keys(&self, key: &str) -> Vec<String> {
        let mut keys = self.alias_keys(key);
        for (needle, aliases) in &self.substring_fallbacks {
            if key.contains(needle) {
                keys.extend(aliases.iter().map(|alias| Self::normalize(alias)));
            }
        }
        keys
    }

    pub fn wanted_keys(&self, names: &[String]) -> HashSet<String> {
        let mut wanted = HashSet::new();

        for name in names {
            let key = Self::normalize(name);
            wanted.extend(self.alias_keys(&key));

            for (needle, aliases) in &self.substring_fallbacks {
                if key.contains(needle) {
                    wanted.extend(aliases.iter().map(|alias| Self::normalize(alias)));
                }
            }
        }

        for fallback in &self.final_fallback {
            wanted.insert(Self::normalize(fallback));
        }

        wanted
    }
}

/// An opened document.
/// Extracted page text together with the selected ranges per page.
type SelectionResult = (String, Vec<(usize, Vec<Rect>)>);

pub struct ReaderDocument {
    text: TextDocument,
    renderer: CpuRenderer,
    fonts: SharedFontProvider,
    font_policy: FontMatchPolicy,
    missing_fonts: bool,
    compact_level: CompactLevel,
    compacted: HashMap<usize, Arc<Scene>>,
    plans: HashMap<usize, Arc<RenderPlan>>,
    /// Text layers kept from a search scan: each page is parsed once, so searching the same
    /// document again (or with another query) does not need to re-parse it.
    text_layers: HashMap<usize, Arc<ofdbox_folio::ir::TextLayer>>,
    /// Glyph-to-Unicode maps built from embedded fonts, keyed by the font asset address.
    ///
    /// Filled by `repair_private_use`, which is not wired up yet: the mobile-web branch
    /// added the machinery for repairing private-use text but nothing calls it.
    #[allow(dead_code)]
    glyph_maps: HashMap<usize, Arc<HashMap<u32, char>>>,
}

#[derive(Clone)]
struct SharedFontProvider {
    state: Arc<Mutex<FontState>>,
}

/// Turn newline-separated aliases with bytes into a font-provider map.
fn font_map(fonts: Vec<(String, Arc<[u8]>)>) -> HashMap<String, Arc<[u8]>> {
    let mut map = HashMap::new();
    for (names, bytes) in fonts {
        for name in names
            .split('\n')
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            let key = FontMatchPolicy::normalize(name);
            if !key.is_empty() {
                map.insert(key, Arc::clone(&bytes));
            }
        }
    }
    map
}

struct FontState {
    fonts: HashMap<String, Arc<[u8]>>,
    policy: FontMatchPolicy,
    fallback: Option<Arc<[u8]>>,
    /// Resolve system fonts on demand.
    ///
    /// Maps family names to font files and reads them on demand instead of scanning
    /// every installed font like fontdb; documents with embedded fonts never get here.
    system: Option<SystemFonts>,
}

impl SharedFontProvider {
    fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(FontState {
                fonts: HashMap::new(),
                policy: FontMatchPolicy::default(),
                fallback: None,
                #[cfg(not(target_arch = "wasm32"))]
                system: Some(SystemFonts::new()),
                #[cfg(target_arch = "wasm32")]
                system: None,
            })),
        }
    }

    /// Current locally registered faces, so a re-layout can open the document again with them.
    fn local_fonts(&self) -> Vec<(String, Arc<[u8]>)> {
        self.state
            .lock()
            .map(|state| {
                state
                    .fonts
                    .iter()
                    .map(|(name, bytes)| (name.clone(), Arc::clone(bytes)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Current fallback face, if one was registered.
    fn fallback_font(&self) -> Option<Arc<[u8]>> {
        self.state
            .lock()
            .ok()
            .and_then(|state| state.fallback.clone())
    }

    fn set_fonts(&self, fonts: HashMap<String, Arc<[u8]>>) {
        if let Ok(mut state) = self.state.lock() {
            state.fonts = fonts;
        }
    }

    fn set_policy(&self, policy: FontMatchPolicy) {
        if let Ok(mut state) = self.state.lock() {
            state.policy = policy;
        }
    }

    fn set_fallback(&self, fallback: Option<Arc<[u8]>>) {
        if let Ok(mut state) = self.state.lock() {
            state.fallback = fallback;
        }
    }
}

impl FontProvider for SharedFontProvider {
    fn load(&mut self, request: &FontRequest<'_>) -> Result<Option<Arc<[u8]>>, FontError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| FontError::new("font state lock poisoned"))?;
        // 1. Injected fonts (local fonts on the web, manually loaded fonts).
        if let Some(bytes) = lookup_local_font(&state.fonts, request, &state.policy) {
            return Ok(Some(bytes));
        }
        // 2. System fonts: read only the file the document actually uses.
        if let Some(system) = state.system.as_mut()
            && let Some(bytes) = system.load(request)?
        {
            return Ok(Some(bytes));
        }
        // 3. Explicitly configured final fallback font.
        Ok(state.fallback.clone())
    }
}

impl ReaderError {
    /// The document requires a password.
    pub fn is_password_required(&self) -> bool {
        matches!(
            self,
            Self::Text(ofdbox_folio::Error::Pdf(
                ofdbox_folio::pdf::PdfError::PasswordRequired
            ))
        )
    }

    /// The supplied password is incorrect.
    pub fn is_password_incorrect(&self) -> bool {
        matches!(
            self,
            Self::Text(ofdbox_folio::Error::Pdf(
                ofdbox_folio::pdf::PdfError::PasswordIncorrect
            ))
        )
    }
}

/// Turns folio's hayro decryption failure into the password error the UI switches on.
///
/// The hayro source reports a missing and a wrong password as the same
/// `Decryption(PasswordProtected)` message, wrapped in a text error by the PDF adapter. The
/// reader knows whether the caller supplied a password, so it can tell "prompt for a password"
/// from "the password was wrong".
fn pdf_password_error(error: ofdbox_folio::Error, password: Option<&str>) -> ReaderError {
    use ofdbox_folio::pdf::PdfError;

    if let ofdbox_folio::Error::Pdf(PdfError::Parse(message)) = &error
        && message.contains("Decryption(PasswordProtected)")
    {
        let kind = if password.is_some() {
            PdfError::PasswordIncorrect
        } else {
            PdfError::PasswordRequired
        };
        return ReaderError::Text(ofdbox_folio::Error::Pdf(kind));
    }
    ReaderError::Text(error)
}

impl ReaderDocument {
    /// Open an OFD, PDF or DOCX document from bytes; the format is detected from content.
    pub fn open_bytes(bytes: Vec<u8>) -> Result<Self, ReaderError> {
        Self::open_bytes_with_password(bytes, None)
    }

    /// Provide a password when opening an encrypted document.
    pub fn open_bytes_with_password(
        bytes: Vec<u8>,
        password: Option<&str>,
    ) -> Result<Self, ReaderError> {
        Self::open_with_fonts(bytes, password, None)
    }

    /// Open a document with fonts already injected.
    ///
    /// DOCX is laid out at open time (Flow → Fixed), so fonts must be injected first;
    /// otherwise the layout misses glyphs and injecting fonts later will not re-layout.
    pub fn open_bytes_with_fonts(
        bytes: Vec<u8>,
        password: Option<&str>,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) -> Result<Self, ReaderError> {
        Self::open_with_fonts(bytes, password, Some((fonts, fallback)))
    }

    /// Open a document with format hints.
    ///
    /// Markdown cannot be detected from its content, so callers that know the file type pass
    /// [`OpenHints::format`]; `base_dir` is used to resolve relative image paths.
    pub fn open_bytes_with_hints(
        bytes: Vec<u8>,
        password: Option<&str>,
        hints: OpenHints,
    ) -> Result<Self, ReaderError> {
        Self::open_bytes_with_hints_and_cache(bytes, password, hints, ReaderCacheOptions::default())
    }

    /// Open a document with both format hints and injected local fonts.
    ///
    /// Needed by hosts without a filesystem (the wasm port): Markdown has no content
    /// signature, so the format has to be passed explicitly, and DOCX/Markdown layout needs
    /// the fonts at open time.
    pub fn open_bytes_with_hints_and_fonts(
        bytes: Vec<u8>,
        password: Option<&str>,
        hints: OpenHints,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) -> Result<Self, ReaderError> {
        Self::open_with_fonts_and_hints(
            bytes,
            password,
            Some((fonts, fallback)),
            hints,
            ReaderCacheOptions::default(),
        )
    }

    /// Open a document with explicit decoded-resource budgets.
    pub fn open_bytes_with_hints_and_cache(
        bytes: Vec<u8>,
        password: Option<&str>,
        hints: OpenHints,
        cache: ReaderCacheOptions,
    ) -> Result<Self, ReaderError> {
        Self::open_with_fonts_and_hints(bytes, password, None, hints, cache)
    }

    /// Open a local document without reading it into a byte buffer first.
    ///
    /// PDF files can use the facade's mmap/hayro path on native targets. Markdown
    /// still needs bytes because it is decoded and laid out from text.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_path_with_hints_and_cache(
        path: impl AsRef<std::path::Path>,
        password: Option<&str>,
        hints: OpenHints,
        cache: ReaderCacheOptions,
    ) -> Result<Self, ReaderError> {
        if hints.format == Some(SourceFormat::Markdown) || hints.base_dir.is_some() {
            let path = path.as_ref();
            let bytes = std::fs::read(path)
                .map_err(|error| ReaderError::Text(ofdbox_folio::Error::Io(error)))?;
            return Self::open_with_fonts_and_hints(bytes, password, None, hints, cache);
        }
        let provider = SharedFontProvider::new();
        let mut options = OpenOptions {
            font_provider: Some(Box::new(provider.clone())),
            password: password.map(str::to_owned),
            format: hints.format,
            ..OpenOptions::default()
        };
        options.cache.max_bytes = cache.page_bytes;
        let text = TextDocument::open_path(path, options)
            .map_err(|error| pdf_password_error(error, password))?;
        Self::from_text(text, provider, cache)
    }

    /// Only the path-based open uses it, which is compiled out on wasm.
    #[cfg(not(target_arch = "wasm32"))]
    fn from_text(
        text: TextDocument,
        provider: SharedFontProvider,
        cache: ReaderCacheOptions,
    ) -> Result<Self, ReaderError> {
        if text.page_count() == 0 {
            return Err(ReaderError::EmptyDocument);
        }
        Ok(Self {
            text,
            renderer: CpuRenderer::new(RenderOptions {
                max_image_cache_bytes: cache.image_bytes as u64,
                ..RenderOptions::default()
            }),
            fonts: provider,
            font_policy: FontMatchPolicy::default(),
            missing_fonts: false,
            compact_level: CompactLevel::Safe,
            compacted: HashMap::new(),
            plans: HashMap::new(),
            text_layers: HashMap::new(),
            glyph_maps: HashMap::new(),
        })
    }

    fn open_with_fonts(
        bytes: Vec<u8>,
        password: Option<&str>,
        fonts: Option<InjectedFonts>,
    ) -> Result<Self, ReaderError> {
        Self::open_with_fonts_and_hints(
            bytes,
            password,
            fonts,
            OpenHints::default(),
            ReaderCacheOptions::default(),
        )
    }

    fn open_with_fonts_and_hints(
        bytes: Vec<u8>,
        password: Option<&str>,
        fonts: Option<InjectedFonts>,
        hints: OpenHints,
        cache: ReaderCacheOptions,
    ) -> Result<Self, ReaderError> {
        let provider = SharedFontProvider::new();
        if let Some((fonts, fallback)) = fonts {
            provider.set_fonts(font_map(fonts));
            provider.set_fallback(fallback);
        }
        let text = if hints.format == Some(SourceFormat::Markdown) {
            let markdown = ofdbox_folio::markdown::MarkdownOptions {
                base_dir: hints.base_dir,
                ..Default::default()
            };
            // The layout pass resolves fonts through the same shared provider so later font
            // injection and the rendered glyphs stay in sync.
            let mut layout_provider = provider.clone();
            TextDocument::from_markdown(
                &bytes,
                &mut layout_provider,
                &markdown,
                ReaderOptions::default(),
            )?
        } else {
            let mut options = OpenOptions {
                font_provider: Some(Box::new(provider.clone())),
                password: password.map(str::to_owned),
                format: hints.format,
                ..OpenOptions::default()
            };
            options.cache.max_bytes = cache.page_bytes;
            TextDocument::open_bytes(bytes, options)
                .map_err(|error| pdf_password_error(error, password))?
        };
        if text.page_count() == 0 {
            return Err(ReaderError::EmptyDocument);
        }
        Ok(Self {
            text,
            renderer: CpuRenderer::new(RenderOptions {
                max_image_cache_bytes: cache.image_bytes as u64,
                ..RenderOptions::default()
            }),
            fonts: provider,
            font_policy: FontMatchPolicy::default(),
            missing_fonts: false,
            compact_level: CompactLevel::Safe,
            compacted: HashMap::new(),
            plans: HashMap::new(),
            text_layers: HashMap::new(),
            glyph_maps: HashMap::new(),
        })
    }

    /// Collect font names declared by the document, used by the web build to query local fonts.
    pub fn font_names(&mut self) -> Result<Vec<String>, ReaderError> {
        Ok(self.text.font_names()?)
    }

    /// Inject local fonts. `names` holds family/fullName/postscriptName separated by newlines.
    pub fn set_local_fonts(&mut self, fonts: Vec<(String, Vec<u8>)>) {
        self.set_local_fonts_shared(
            fonts
                .into_iter()
                .map(|(names, bytes)| (names, Arc::from(bytes)))
                .collect(),
        );
    }

    /// Inject local fonts (shared bytes).
    ///
    /// The desktop keeps both a text session and a tile display core, so font bytes
    /// are shared through [`Arc`] instead of copying a full CJK font twice.
    /// Source format of the open document.
    pub fn format(&self) -> ofdbox_folio::ir::SourceFormat {
        self.text.format()
    }

    /// Faces registered locally, so a re-layout can open the document again with them.
    pub fn local_fonts(&self) -> Vec<(String, Arc<[u8]>)> {
        self.fonts.local_fonts()
    }

    /// Fallback face, if one was registered.
    pub fn fallback_font(&self) -> Option<Arc<[u8]>> {
        self.fonts.fallback_font()
    }

    pub fn set_local_fonts_shared(&mut self, fonts: Vec<(String, Arc<[u8]>)>) {
        self.fonts.set_fonts(font_map(fonts));
        self.text.clear_cache();
        self.missing_fonts = false;
    }

    /// Set the font matching policy.
    pub fn set_font_policy(&mut self, policy: FontMatchPolicy) {
        self.font_policy = policy.clone();
        self.fonts.set_policy(policy);
        self.text.clear_cache();
    }

    /// Current font matching policy.
    pub fn font_policy(&self) -> &FontMatchPolicy {
        &self.font_policy
    }

    /// Set the final fallback font. Only used when the text carries Unicode info.
    pub fn set_fallback_font(&mut self, bytes: Vec<u8>) {
        self.set_fallback_font_shared(Arc::from(bytes));
    }

    /// Set the final fallback font (shared bytes).
    pub fn set_fallback_font_shared(&mut self, bytes: Arc<[u8]>) {
        self.fonts.set_fallback(Some(bytes));
        self.text.clear_cache();
        self.missing_fonts = false;
    }

    /// Clear the final fallback font.
    pub fn clear_fallback_font(&mut self) {
        self.fonts.set_fallback(None);
        self.text.clear_cache();
        self.missing_fonts = false;
    }

    /// Release parsed page content.
    ///
    /// Image-heavy documents (scans, newspapers) can decode dozens of MB per page;
    /// thumbnails would cache every page, so an 8-page document could take hundreds of MB.
    /// Content is re-parsed on demand (hit testing, rendering, search).
    pub fn clear_page_cache(&mut self) {
        self.text.clear_cache();
        self.compacted.clear();
        self.plans.clear();
    }

    /// Set the scene compaction level used for rendering.
    ///
    /// Compaction only affects the render copy; the original scene, the text layer
    /// and export paths stay untouched.
    pub fn set_compact_level(&mut self, level: CompactLevel) {
        if self.compact_level != level {
            self.compact_level = level;
            self.compacted.clear();
            self.plans.clear();
        }
    }

    /// Current scene compaction level.
    pub fn compact_level(&self) -> CompactLevel {
        self.compact_level
    }

    /// Render copy of a page scene: compacted once, then cached.
    fn scene_for_render(&mut self, index: usize, page: &ofdbox_folio::ir::Page) -> Arc<Scene> {
        if let Some(scene) = self.compacted.get(&index) {
            return Arc::clone(scene);
        }
        let options = CompactOptions::for_level(self.compact_level);
        let (scene, _stats) = page.content.compact_with(&options);
        let scene = Arc::new(scene);
        if self.compacted.len() >= COMPACT_CACHE_PAGES {
            self.compacted.clear();
        }
        self.compacted.insert(index, Arc::clone(&scene));
        scene
    }

    /// Release the renderer image/font caches (64 MB cap; only affects later rendering speed).
    pub fn clear_render_caches(&mut self) {
        self.renderer.clear_caches();
    }

    /// Page count.
    pub fn page_count(&self) -> usize {
        self.text.page_count()
    }

    /// Page-cache statistics.
    pub fn cache_stats(&self) -> ofdbox_folio::CacheStats {
        self.text.cache_stats()
    }

    /// Document outline.
    pub fn outline(&self) -> &[OutlineItem] {
        &self.text.info().outline
    }

    /// Document attachments.
    pub fn attachments(&self) -> &[AttachmentInfo] {
        self.text.attachments()
    }

    /// Read attachment content.
    pub fn attachment_bytes(&mut self, id: AttachmentId) -> Result<Vec<u8>, ReaderError> {
        Ok(self.text.attachment_bytes(id)?.to_vec())
    }

    /// Page size in millimeters.
    /// Page size in millimeters.
    ///
    /// Read page info without loading page content: continuous scrolling needs all
    /// page sizes up front; loading content per page makes open time linear (a 135-page PDF takes seconds).
    pub fn page_size(&mut self, index: usize) -> Result<(f64, f64), ReaderError> {
        let size = self.text.page_info(index)?.display_size();
        Ok((size.width, size.height))
    }

    /// Hit test: which character contains the given page coordinate (mm, top-left origin).
    pub fn hit_test(
        &mut self,
        page: usize,
        x: f64,
        y: f64,
    ) -> Result<Option<TextPosition>, ReaderError> {
        Ok(self.text.hit_test(page, Point::new(x, y))?)
    }

    /// Selection text between anchor and focus.
    ///
    /// Walks the repaired text layers instead of the document's own copy, so text recovered from
    /// the embedded font's cmap (fonts without a ToUnicode CMap) is what gets copied.
    pub fn selection_text_between(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<String, ReaderError> {
        let range = Selection { anchor, focus }.range();
        if range.start == range.end {
            return Ok(String::new());
        }
        let mut output = String::new();
        for page in range.start.page..=range.end.page {
            let layer = self.text_layer(page)?;
            let Some(local) = local_range(&layer, &range, page) else {
                continue;
            };
            let text = ofdbox_folio::ir::selection_text(&layer, &local);
            if text.is_empty() {
                continue;
            }
            if !output.is_empty() {
                output.push('\n');
            }
            output.push_str(&text);
        }
        Ok(output)
    }

    /// Page rectangles covered by the selection (mm).
    pub fn selection_rects_between(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<Vec<(usize, Vec<Rect>)>, ReaderError> {
        let range = Selection { anchor, focus }.range();
        if range.start == range.end {
            return Ok(Vec::new());
        }
        let mut pages = Vec::new();
        for page in range.start.page..=range.end.page {
            let layer = self.text_layer(page)?;
            let Some(local) = local_range(&layer, &range, page) else {
                continue;
            };
            let rects = ofdbox_folio::ir::selection_rects(&layer, &local);
            if !rects.is_empty() {
                pages.push((page, rects));
            }
        }
        Ok(pages)
    }

    /// Read the plain text of one page.
    pub fn page_text(&mut self, index: usize) -> Result<String, ReaderError> {
        Ok(self.text.page_text(index)?)
    }

    /// Cross-page search.
    pub fn search(&mut self, query: &str) -> Result<Vec<SearchHitInfo>, ReaderError> {
        let query = SearchQuery {
            text: query.to_owned(),
            case_sensitive: false,
            whole_word: false,
        };
        let hits = self.text.search_all(&query)?;
        Ok(hits
            .into_iter()
            .map(|hit| SearchHitInfo {
                page: hit.range.start.page,
                start_item: hit.range.start.item,
                start_char: hit.range.start.char_offset,
                end_item: hit.range.end.item,
                end_char: hit.range.end.char_offset,
            })
            .collect())
    }

    /// Advance a text position by one character, staying inside the page.
    ///
    /// Selection ranges are half-open, so a drag that ends on a character must extend the end
    /// position by one to include it.
    pub fn extend_position(&mut self, position: TextPosition) -> Result<TextPosition, ReaderError> {
        let layer = self.text_layer(position.page)?;
        let Some(item) = layer.items.get(position.item as usize) else {
            return Ok(position);
        };
        let length = item.run.char_count() as u32;
        if position.char_offset + 1 < length {
            return Ok(TextPosition {
                char_offset: position.char_offset + 1,
                ..position
            });
        }
        // Keep the end position on this item when it ends its line: moving to the next item would
        // include the first glyph of the following line instead. The end is exclusive, so the
        // position must sit one character past the last glyph for that glyph to be selected.
        let ends_line = layer
            .lines
            .iter()
            .any(|line| line.items.end == position.item + 1);
        if ends_line {
            return Ok(TextPosition {
                char_offset: length,
                ..position
            });
        }
        if (position.item as usize) + 1 < layer.items.len() {
            return Ok(TextPosition {
                item: position.item + 1,
                char_offset: 0,
                ..position
            });
        }
        Ok(position)
    }

    /// Hit test that snaps to the nearest text when the point is outside every glyph box.
    ///
    /// A drag that ends just past the last glyph of a line (inside the line box but outside the
    /// item box) returned `None`, so the final character could never be selected.
    pub fn hit_test_nearest(
        &mut self,
        page: usize,
        x: f64,
        y: f64,
    ) -> Result<Option<TextPosition>, ReaderError> {
        let layer = self.text_layer(page)?;
        let point = ofdbox_folio::ir::Point::new(x, y);
        if let Some(position) = ofdbox_folio::ir::hit_test(&layer, point) {
            return Ok(Some(position));
        }
        let mut best: Option<(f64, TextPosition)> = None;
        for line in &layer.lines {
            for index in line.items.clone() {
                let Some(item) = layer.items.get(index as usize) else {
                    continue;
                };
                let bbox = item.bbox;
                // Stay on the line under the pointer: with a wide vertical window the first item
                // of the next line could win at the end of the current one, and the highlight
                // jumped a line down while the last glyphs stayed unselected.
                let dy = if y < bbox.y {
                    bbox.y - y
                } else if y > bbox.y + bbox.height {
                    y - (bbox.y + bbox.height)
                } else {
                    0.0
                };
                if dy > bbox.height * 0.6 {
                    continue;
                }
                let dx = if x < bbox.x {
                    bbox.x - x
                } else if x > bbox.x + bbox.width {
                    x - (bbox.x + bbox.width)
                } else {
                    0.0
                };
                // Past the item's right edge the point is no longer "inside" its box (the test is
                // half-open), so clamping to the edge still missed and the drag kept the previous
                // selection: take the position just past the item's last glyph instead.
                let crossed = x > bbox.x + bbox.width * 0.98;
                let position = if crossed {
                    let length = item.run.char_count() as u32;
                    Some(TextPosition {
                        page: layer.page,
                        item: index,
                        char_offset: length,
                    })
                } else {
                    let inset = (bbox.width * 0.02).clamp(0.02, 0.4);
                    let clamped = ofdbox_folio::ir::Point::new(
                        x.clamp(bbox.x + inset, bbox.x + bbox.width - inset),
                        bbox.y + bbox.height / 2.0,
                    );
                    ofdbox_folio::ir::hit_test(&layer, clamped)
                };
                let Some(position) = position else {
                    continue;
                };
                let distance = dx + dy * 4.0;
                if best.is_none_or(|(current, _)| distance < current) {
                    best = Some((distance, position));
                }
            }
        }
        Ok(best.map(|(_, position)| position))
    }

    /// Search one page only (streaming search scans page by page).
    pub fn search_page(
        &mut self,
        page: usize,
        query: &str,
    ) -> Result<Vec<SearchHitInfo>, ReaderError> {
        let query = SearchQuery {
            text: query.to_owned(),
            case_sensitive: false,
            whole_word: false,
        };
        let layer = self.text_layer(page)?;
        Ok(ofdbox_folio::ir::search(&layer, &query)
            .into_iter()
            .map(|hit| SearchHitInfo {
                page: hit.range.start.page,
                start_item: hit.range.start.item,
                start_char: hit.range.start.char_offset,
                end_item: hit.range.end.item,
                end_char: hit.range.end.char_offset,
            })
            .collect())
    }

    /// Cross-page search that reports the hits of each page as soon as it has been scanned.
    ///
    /// A full-text scan parses every page (tens of milliseconds each), so a long document needs
    /// tens of seconds; streaming lets the UI show the first results immediately and stop early
    /// (`on_page` returns `false`). `on_page` receives the page that was just searched, the total
    /// page count and the hits found on it.
    pub fn search_stream(
        &mut self,
        query: &str,
        mut on_page: impl FnMut(usize, usize, Vec<SearchHitInfo>) -> bool,
    ) -> Result<usize, ReaderError> {
        let query = SearchQuery {
            text: query.to_owned(),
            case_sensitive: false,
            whole_word: false,
        };
        let pending = std::cell::RefCell::new(Vec::<SearchHitInfo>::new());
        let stop = std::cell::Cell::new(false);
        let mut scanned = 0usize;
        let mut total = 0usize;
        {
            let mut visit = |hit: &ofdbox_folio::SearchHit| {
                pending.borrow_mut().push(SearchHitInfo {
                    page: hit.range.start.page,
                    start_item: hit.range.start.item,
                    start_char: hit.range.start.char_offset,
                    end_item: hit.range.end.item,
                    end_char: hit.range.end.char_offset,
                });
                !stop.get()
            };
            let mut progress = |update: ofdbox_folio::SearchProgress| {
                total = update.page_count;
                // The callback fires before the next page is parsed, so whatever is pending
                // belongs to the page that was just finished.
                let batch = std::mem::take(&mut *pending.borrow_mut());
                if !batch.is_empty() && !on_page(scanned, update.page_count, batch) {
                    stop.set(true);
                }
                scanned = update.page;
            };
            self.text
                .search_with_progress(&query, &mut visit, &mut progress)?;
        }
        if !stop.get() {
            let batch = std::mem::take(&mut *pending.borrow_mut());
            if !batch.is_empty() {
                on_page(scanned, total.max(scanned + 1), batch);
            }
        }
        Ok(total)
    }

    /// Cross-page selection by page character offsets.
    pub fn selection_text(
        &mut self,
        start_page: usize,
        start_char: u32,
        end_page: usize,
        end_char: u32,
    ) -> Result<String, ReaderError> {
        let start = self.text.text_position(start_page, start_char)?;
        let end = self.text.text_position(end_page, end_char)?;
        let selection = Selection {
            anchor: start,
            focus: end,
        };
        Ok(self.text.selection_text(&selection)?)
    }

    /// Render the given page.
    pub fn render_page(&mut self, index: usize, dpi: f64) -> Result<RenderedPage, ReaderError> {
        let page = self.load_page(index)?;
        self.render_loaded(index, &page, dpi)
    }

    /// Render a page as a thumbnail, choosing a DPI so the longer side fits `max_dimension`.
    pub fn render_thumbnail(
        &mut self,
        index: usize,
        thumbnail: ThumbnailOptions,
    ) -> Result<RenderedPage, ReaderError> {
        let page = self.load_page(index)?;
        let dpi = thumbnail_dpi(page.display_size(), thumbnail);
        self.render_loaded(index, &page, dpi)
    }

    /// Page content tree.
    ///
    /// The display core rasterizes arbitrary regions/DPI with it; the page is parsed once and cached.
    pub fn page(&mut self, index: usize) -> Result<Arc<ofdbox_folio::ir::Page>, ReaderError> {
        self.load_page(index)
    }

    /// Builds or reuses the render plan for a page.
    ///
    /// The plan is derived from the same compacted scene used by raster tiles, so
    /// parsing and scene preparation are shared across all render paths.
    pub fn page_plan(&mut self, index: usize) -> Result<Arc<RenderPlan>, ReaderError> {
        if let Some(plan) = self.plans.get(&index) {
            return Ok(Arc::clone(plan));
        }
        let page = self.load_page(index)?;
        let scene = self.scene_for_render(index, &page);
        let plan = Arc::new(RenderPlan::from_scene(&scene));
        if self.plans.len() >= COMPACT_CACHE_PAGES {
            self.plans.clear();
        }
        self.plans.insert(index, Arc::clone(&plan));
        Ok(plan)
    }

    /// Text layer of a page, reusing the copy kept by a previous scan.
    fn text_layer(
        &mut self,
        index: usize,
    ) -> Result<Arc<ofdbox_folio::ir::TextLayer>, ReaderError> {
        if let Some(layer) = self.text_layers.get(&index) {
            return Ok(Arc::clone(layer));
        }
        let page = self.load_page(index)?;
        let layer = Arc::new(page.text.clone());
        if self.text_layers.len() >= TEXT_CACHE_PAGES {
            self.text_layers.clear();
        }
        self.text_layers.insert(index, Arc::clone(&layer));
        Ok(layer)
    }

    /// Replace private-use code points with the real characters.
    ///
    /// A PDF font without a ToUnicode CMap leaves the extractor with glyph ids only, which end up
    /// in the private use area and copy as boxes. WPS and other readers recover the text by
    /// consulting the embedded font's `cmap`; this does the same, through the cluster mapping.
    #[allow(dead_code)]
    fn repair_private_use(&mut self, layer: &mut ofdbox_folio::ir::TextLayer) {
        for item in &mut layer.items {
            if !item.run.text.chars().any(needs_repair) {
                continue;
            }
            let key = std::sync::Arc::as_ptr(&item.font) as usize;
            let map = if let Some(map) = self.glyph_maps.get(&key) {
                std::sync::Arc::clone(map)
            } else {
                let map = std::sync::Arc::new(reverse_cmap(&item.font));
                self.glyph_maps.insert(key, std::sync::Arc::clone(&map));
                map
            };
            if map.is_empty() {
                continue;
            }
            let run = &item.run;
            // Prefer rebuilding the whole text from the glyphs: it also restores characters the
            // extractor dropped (the text can be shorter than the glyph list), and keeps the
            // one-character-per-glyph cluster mapping the selection code relies on.
            if let Some(rebuilt) = rebuild_from_glyphs(run, &map) {
                item.run = std::sync::Arc::new(rebuilt);
                continue;
            }
            let mut chars: Vec<char> = run.text.chars().collect();
            let mut changed = false;
            for cluster in &run.clusters {
                for glyph_index in cluster.glyph_start..cluster.glyph_end {
                    let Some(glyph) = run.glyphs.get(glyph_index as usize) else {
                        continue;
                    };
                    let Some(replacement) = map.get(&glyph.id) else {
                        continue;
                    };
                    for index in cluster.text_start..cluster.text_end {
                        if let Some(slot) = chars.get_mut(index as usize)
                            && needs_repair(*slot)
                        {
                            *slot = *replacement;
                            changed = true;
                        }
                    }
                    break;
                }
            }
            if changed {
                item.run = std::sync::Arc::new(ofdbox_folio::ir::GlyphRun::new(
                    chars.into_iter().collect::<String>(),
                    run.glyphs.clone(),
                    run.clusters.clone(),
                ));
            }
        }
    }
    fn load_page(&mut self, index: usize) -> Result<Arc<ofdbox_folio::ir::Page>, ReaderError> {
        if index >= self.page_count() {
            return Err(ReaderError::PageOutOfRange(index));
        }
        Ok(self.text.page(index)?)
    }

    fn render_loaded(
        &mut self,
        index: usize,
        page: &ofdbox_folio::ir::Page,
        dpi: f64,
    ) -> Result<RenderedPage, ReaderError> {
        let scene = self.scene_for_render(index, page);
        let mut target = RasterTarget::from_size(page.display_size(), dpi)?;
        let result = self.renderer.render_scene(&scene, &mut target);
        // Drain diagnostics regardless of success so they do not leak into the next page.
        let diagnostics = self.renderer.take_report().diagnostics;
        result?;
        self.missing_fonts = page.content.diagnostics.iter().any(|diagnostic| {
            matches!(
                diagnostic.code,
                DiagnosticCode::Font | DiagnosticCode::MissingFont
            )
        });
        encode_png(&target, diagnostics)
    }

    /// Whether the last page build was missing fonts.
    pub fn has_missing_fonts(&self) -> bool {
        self.missing_fonts
    }
}

fn encode_png(
    target: &RasterTarget,
    diagnostics: Vec<Diagnostic>,
) -> Result<RenderedPage, ReaderError> {
    let width = u32::from(target.width());
    let height = u32::from(target.height());
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| ReaderError::Png(error.to_string()))?;
        writer
            .write_image_data(target.data())
            .map_err(|error| ReaderError::Png(error.to_string()))?;
    }
    Ok(RenderedPage {
        width,
        height,
        png,
        diagnostics,
    })
}

fn thumbnail_dpi(size: Size, options: ThumbnailOptions) -> f64 {
    let max_dpi = if options.max_dpi.is_finite() {
        options.max_dpi.clamp(1.0, 600.0)
    } else {
        30.0
    };

    let max_mm = size.width.max(size.height);
    if !(max_mm.is_finite() && max_mm > 0.0) {
        return max_dpi;
    }

    let max_dimension = options.max_dimension.clamp(16, 4096);
    let dpi_by_size = f64::from(max_dimension) * 25.4 / max_mm;
    dpi_by_size.min(max_dpi).max(1.0)
}

fn lookup_local_font(
    fonts: &HashMap<String, Arc<[u8]>>,
    request: &FontRequest<'_>,
    policy: &FontMatchPolicy,
) -> Option<Arc<[u8]>> {
    let mut candidates = Vec::new();

    for name in [request.family_name, request.font_name]
        .into_iter()
        .flatten()
    {
        candidates.push(FontMatchPolicy::normalize(name));
    }

    if let Some(file) = request.font_file {
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        candidates.push(FontMatchPolicy::normalize(stem));
    }

    for key in candidates.into_iter().filter(|key| !key.is_empty()) {
        for alias in policy.candidate_keys(&key) {
            if let Some(bytes) = fonts.get(&alias) {
                return Some(Arc::clone(bytes));
            }
        }
    }

    None
}
/// Where an open document came from.
///
/// Kept for [`ReaderSession::relayout`]: flow formats are laid out at open time against the
/// fonts that exist then, so the same input has to be run again once more fonts are registered.
#[derive(Clone)]
enum OpenSource {
    /// Bytes handed in by the caller.
    Bytes {
        bytes: Vec<u8>,
        password: Option<String>,
        hints: OpenHints,
    },
    /// Path the shell opened directly.
    #[cfg(not(target_arch = "wasm32"))]
    Path {
        path: std::path::PathBuf,
        password: Option<String>,
        hints: OpenHints,
    },
}

/// One reading session.
pub struct ReaderSession {
    document: Option<ReaderDocument>,
    current: usize,
    dpi: f64,
    thumbnail_options: ThumbnailOptions,
    font_policy: FontMatchPolicy,
    compact_level: CompactLevel,
    /// Input the document was opened from, so `relayout` can run it again with the fonts that
    /// arrived afterwards. Flow formats (DOCX, Markdown) are laid out at open time, so a font
    /// injected later has no effect until the layout runs again.
    source: Option<OpenSource>,
}

impl Default for ReaderSession {
    fn default() -> Self {
        Self {
            document: None,
            current: 0,
            dpi: 144.0,
            thumbnail_options: ThumbnailOptions::default(),
            font_policy: FontMatchPolicy::default(),
            compact_level: CompactLevel::Safe,
            source: None,
        }
    }
}

impl ReaderSession {
    /// Search one page only (streaming search scans page by page).
    pub fn search_page(
        &mut self,
        page: usize,
        query: &str,
    ) -> Result<Vec<SearchHitInfo>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.search_page(page, query)
    }
    /// Release parsed page content (image documents can use dozens of MB per page).
    pub fn clear_page_cache(&mut self) {
        if let Some(document) = self.document.as_mut() {
            document.clear_page_cache();
        }
    }

    /// Set the scene compaction level used for rendering.
    ///
    /// Compaction only affects the render copy; text selection, search and export
    /// keep using the original scene.
    pub fn set_compact_level(&mut self, level: CompactLevel) {
        self.compact_level = level;
        if let Some(document) = self.document.as_mut() {
            document.set_compact_level(level);
        }
    }

    /// Current scene compaction level.
    pub fn compact_level(&self) -> CompactLevel {
        self.compact_level
    }

    /// Release renderer caches (decoded images and fonts, 64 MB cap).
    pub fn clear_render_caches(&mut self) {
        if let Some(document) = self.document.as_mut() {
            document.clear_render_caches();
        }
    }

    /// Open a document and return the page count.
    pub fn open_bytes(&mut self, bytes: Vec<u8>) -> Result<usize, ReaderError> {
        self.open_bytes_with_password(bytes, None)
    }

    /// Open an encrypted document and return the page count.
    pub fn open_bytes_with_password(
        &mut self,
        bytes: Vec<u8>,
        password: Option<&str>,
    ) -> Result<usize, ReaderError> {
        self.source = Some(OpenSource::Bytes {
            bytes: bytes.clone(),
            password: password.map(str::to_owned),
            hints: OpenHints::default(),
        });
        let mut document = ReaderDocument::open_bytes_with_password(bytes, password)?;
        let count = document.page_count();
        document.set_font_policy(self.font_policy.clone());
        document.set_compact_level(self.compact_level);
        self.document = Some(document);
        self.current = 0;
        Ok(count)
    }

    /// Open a document with fonts already injected (DOCX layout needs them up front).
    pub fn open_bytes_with_fonts(
        &mut self,
        bytes: Vec<u8>,
        password: Option<&str>,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) -> Result<usize, ReaderError> {
        self.source = Some(OpenSource::Bytes {
            bytes: bytes.clone(),
            password: password.map(str::to_owned),
            hints: OpenHints::default(),
        });
        let mut document = ReaderDocument::open_bytes_with_fonts(bytes, password, fonts, fallback)?;
        let count = document.page_count();
        document.set_font_policy(self.font_policy.clone());
        document.set_compact_level(self.compact_level);
        self.document = Some(document);
        self.current = 0;
        Ok(count)
    }

    /// Open a document with format hints and injected fonts.
    pub fn open_bytes_with_hints_and_fonts(
        &mut self,
        bytes: Vec<u8>,
        password: Option<&str>,
        hints: OpenHints,
        fonts: Vec<(String, Arc<[u8]>)>,
        fallback: Option<Arc<[u8]>>,
    ) -> Result<usize, ReaderError> {
        self.source = Some(OpenSource::Bytes {
            bytes: bytes.clone(),
            password: password.map(str::to_owned),
            hints: hints.clone(),
        });
        let mut document = ReaderDocument::open_bytes_with_hints_and_fonts(
            bytes, password, hints, fonts, fallback,
        )?;
        let count = document.page_count();
        document.set_font_policy(self.font_policy.clone());
        document.set_compact_level(self.compact_level);
        self.document = Some(document);
        self.current = 0;
        Ok(count)
    }

    /// Open a document with format hints and return the page count.
    pub fn open_bytes_with_hints(
        &mut self,
        bytes: Vec<u8>,
        password: Option<&str>,
        hints: OpenHints,
    ) -> Result<usize, ReaderError> {
        self.open_bytes_with_hints_and_cache(bytes, password, hints, ReaderCacheOptions::default())
    }

    /// Open a document with explicit decoded-resource budgets.
    pub fn open_bytes_with_hints_and_cache(
        &mut self,
        bytes: Vec<u8>,
        password: Option<&str>,
        hints: OpenHints,
        cache: ReaderCacheOptions,
    ) -> Result<usize, ReaderError> {
        self.source = Some(OpenSource::Bytes {
            bytes: bytes.clone(),
            password: password.map(str::to_owned),
            hints: hints.clone(),
        });
        let mut document =
            ReaderDocument::open_bytes_with_hints_and_cache(bytes, password, hints, cache)?;
        let count = document.page_count();
        document.set_font_policy(self.font_policy.clone());
        document.set_compact_level(self.compact_level);
        self.document = Some(document);
        self.current = 0;
        Ok(count)
    }

    /// Open a local document without loading it into a byte buffer first.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_path_with_hints_and_cache(
        &mut self,
        path: impl AsRef<std::path::Path>,
        password: Option<&str>,
        hints: OpenHints,
        cache: ReaderCacheOptions,
    ) -> Result<usize, ReaderError> {
        self.source = Some(OpenSource::Path {
            path: path.as_ref().to_path_buf(),
            password: password.map(str::to_owned),
            hints: hints.clone(),
        });
        let mut document =
            ReaderDocument::open_path_with_hints_and_cache(path, password, hints, cache)?;
        let count = document.page_count();
        document.set_font_policy(self.font_policy.clone());
        document.set_compact_level(self.compact_level);
        self.document = Some(document);
        self.current = 0;
        Ok(count)
    }

    /// Open the document again with the fonts registered now.
    ///
    /// Flow formats (DOCX, Markdown) are laid out when they are opened, against whatever fonts
    /// exist then - a font registered afterwards never reaches the pages, and the placeholders
    /// the fallback metrics produced stay on screen. Re-running the open with the current fonts
    /// lays the document out again; the page count can change, so it is returned.
    pub fn relayout(&mut self) -> Result<usize, ReaderError> {
        // Only the flow formats tie their layout to the fonts: OFD and PDF carry their own
        // positions, so re-parsing them to place glyphs again would cost a full open for nothing.
        let flow = matches!(
            self.document.as_ref().map(ReaderDocument::format),
            Some(ofdbox_folio::ir::SourceFormat::Docx | ofdbox_folio::ir::SourceFormat::Markdown)
        );
        if !flow {
            return Ok(self.page_count());
        }
        let Some(source) = self.source.clone() else {
            return Ok(self.page_count());
        };
        let (fonts, fallback) = self
            .document
            .as_ref()
            .map(|document| (document.local_fonts(), document.fallback_font()))
            .unwrap_or_default();
        match source {
            OpenSource::Bytes {
                bytes,
                password,
                hints,
            } => self.open_bytes_with_hints_and_fonts(
                bytes,
                password.as_deref(),
                hints,
                fonts,
                fallback,
            ),
            #[cfg(not(target_arch = "wasm32"))]
            OpenSource::Path {
                path,
                password,
                hints,
            } => {
                let bytes = std::fs::read(&path)
                    .map_err(|error| ReaderError::Text(ofdbox_folio::Error::Io(error)))?;
                self.open_bytes_with_hints_and_fonts(
                    bytes,
                    password.as_deref(),
                    hints,
                    fonts,
                    fallback,
                )
            }
        }
    }

    /// Whether a document is open.
    pub fn is_open(&self) -> bool {
        self.document.is_some()
    }

    /// Page count.
    pub fn page_count(&self) -> usize {
        self.document.as_ref().map_or(0, ReaderDocument::page_count)
    }

    /// Page-cache statistics.
    pub fn cache_stats(&self) -> ofdbox_folio::CacheStats {
        self.document.as_ref().map_or_else(
            ofdbox_folio::CacheStats::default,
            ReaderDocument::cache_stats,
        )
    }

    /// Document outline; empty when no document is open.
    pub fn outline(&self) -> &[OutlineItem] {
        self.document
            .as_ref()
            .map_or(&[], |document| document.outline())
    }

    /// Document attachments; empty when no document is open.
    pub fn attachments(&self) -> &[AttachmentInfo] {
        self.document
            .as_ref()
            .map_or(&[], |document| document.attachments())
    }

    /// Read attachment content.
    pub fn attachment_bytes(&mut self, id: AttachmentId) -> Result<Vec<u8>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.attachment_bytes(id)
    }

    /// Page size in millimeters.
    pub fn page_size(&mut self, index: usize) -> Result<(f64, f64), ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.page_size(index)
    }

    /// Get the page content tree so the display core can rasterize regions/DPI itself.
    pub fn page(&mut self, index: usize) -> Result<Arc<ofdbox_folio::ir::Page>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.page(index)
    }

    /// Builds or reuses the render plan for a page.
    pub fn page_plan(&mut self, index: usize) -> Result<Arc<RenderPlan>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.page_plan(index)
    }

    /// Fetch all page sizes (mm) at once for continuous-scroll layout.
    pub fn page_sizes(&mut self) -> Result<Vec<(f64, f64)>, ReaderError> {
        let count = self.page_count();
        let mut sizes = Vec::with_capacity(count);
        for index in 0..count {
            sizes.push(self.page_size(index)?);
        }
        Ok(sizes)
    }

    /// Hit test: which character contains the given page coordinate (mm, top-left origin).
    pub fn hit_test(
        &mut self,
        page: usize,
        x: f64,
        y: f64,
    ) -> Result<Option<TextPosition>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.hit_test_nearest(page, x, y)
    }

    /// Selection text between anchor and focus.
    pub fn selection_text_between(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<String, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.selection_text_between(anchor, focus)
    }

    /// Page rectangles covered by the selection (mm).
    pub fn selection_rects_between(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<Vec<(usize, Vec<Rect>)>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.selection_rects_between(anchor, focus)
    }

    /// Current page index (0-based).
    pub fn current_page(&self) -> usize {
        self.current
    }

    /// Set the current page.
    pub fn set_page(&mut self, index: usize) -> Result<(), ReaderError> {
        let count = self.page_count();
        if index >= count {
            return Err(ReaderError::PageOutOfRange(index));
        }
        self.current = index;
        Ok(())
    }

    /// Next page; returns `false` when already on the last page.
    pub fn next_page(&mut self) -> bool {
        if self.current + 1 < self.page_count() {
            self.current += 1;
            true
        } else {
            false
        }
    }

    /// Previous page; returns `false` when already on the first page.
    pub fn prev_page(&mut self) -> bool {
        if self.current > 0 {
            self.current -= 1;
            true
        } else {
            false
        }
    }

    /// Render the current page.
    pub fn render_current(&mut self) -> Result<RenderedPage, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.render_page(self.current, self.dpi)
    }

    /// Render a page at the current page DPI, used by continuous scrolling.
    pub fn render_page(&mut self, index: usize) -> Result<RenderedPage, ReaderError> {
        let count = self.page_count();
        if index >= count {
            return Err(ReaderError::PageOutOfRange(index));
        }
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.render_page(index, self.dpi)
    }

    /// Render a page as a thumbnail (fixed 30 DPI).
    pub fn render_thumbnail(&mut self, index: usize) -> Result<RenderedPage, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.render_thumbnail(index, self.thumbnail_options)
    }

    /// Font names declared by the current document.
    pub fn has_missing_fonts(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(ReaderDocument::has_missing_fonts)
    }

    /// Cross-page search.
    pub fn search(&mut self, query: &str) -> Result<Vec<SearchHitInfo>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.search(query)
    }

    /// Cross-page selection by page character offsets.
    pub fn selection_text(
        &mut self,
        start_page: usize,
        start_char: u32,
        end_page: usize,
        end_char: u32,
    ) -> Result<String, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.selection_text(start_page, start_char, end_page, end_char)
    }

    /// Selection text and rectangles with the character under `focus` included.
    pub fn selection_inclusive(
        &mut self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<SelectionResult, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        let end = document.extend_position(focus)?;
        let text = document.selection_text_between(anchor, end)?;
        let rects = document.selection_rects_between(anchor, end)?;
        Ok((text, rects))
    }

    /// Read the plain text of one page.
    pub fn page_text(&mut self, index: usize) -> Result<String, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.page_text(index)
    }

    pub fn font_names(&mut self) -> Result<Vec<String>, ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.font_names()
    }

    /// Inject local fonts.
    pub fn set_local_fonts(&mut self, fonts: Vec<(String, Vec<u8>)>) -> Result<(), ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.set_local_fonts(fonts);
        Ok(())
    }

    /// Inject local fonts (shared bytes; the desktop reuses them across both documents).
    pub fn set_local_fonts_shared(
        &mut self,
        fonts: Vec<(String, Arc<[u8]>)>,
    ) -> Result<(), ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.set_local_fonts_shared(fonts);
        Ok(())
    }

    pub fn set_font_policy(&mut self, policy: FontMatchPolicy) {
        self.font_policy = policy.clone();
        if let Some(document) = self.document.as_mut() {
            document.set_font_policy(policy);
        }
    }

    pub fn font_policy(&self) -> &FontMatchPolicy {
        &self.font_policy
    }

    pub fn set_fallback_font(&mut self, bytes: Vec<u8>) -> Result<(), ReaderError> {
        self.set_fallback_font_shared(Arc::from(bytes))
    }

    /// Set the final fallback font (shared bytes).
    pub fn set_fallback_font_shared(&mut self, bytes: Arc<[u8]>) -> Result<(), ReaderError> {
        let document = self.document.as_mut().ok_or(ReaderError::NoDocument)?;
        document.set_fallback_font_shared(bytes);
        Ok(())
    }

    pub fn clear_fallback_font(&mut self) {
        if let Some(document) = self.document.as_mut() {
            document.clear_fallback_font();
        }
    }

    /// Set the render DPI.
    pub fn set_thumbnail_options(&mut self, options: ThumbnailOptions) {
        self.thumbnail_options = options;
    }

    pub fn thumbnail_options(&self) -> ThumbnailOptions {
        self.thumbnail_options
    }

    pub fn set_dpi(&mut self, dpi: f64) {
        self.dpi = dpi;
    }

    /// Current render DPI.
    pub fn dpi(&self) -> f64 {
        self.dpi
    }
}

/// Number of glyphs in a run (diagnostics).
#[allow(dead_code)]
fn run_glyph_count(run: &ofdbox_folio::ir::GlyphRun) -> usize {
    run.glyphs.len()
}
/// Rebuild a run's text from its glyph ids when the font maps every glyph.
#[allow(dead_code)]
fn rebuild_from_glyphs(
    run: &ofdbox_folio::ir::GlyphRun,
    map: &HashMap<u32, char>,
) -> Option<ofdbox_folio::ir::GlyphRun> {
    if run.glyphs.is_empty() {
        return None;
    }
    let mut text = String::with_capacity(run.glyphs.len());
    for glyph in &run.glyphs {
        text.push(*map.get(&glyph.id)?);
    }
    let mut clusters = Vec::with_capacity(run.glyphs.len());
    for index in 0..run.glyphs.len() as u32 {
        clusters.push(ofdbox_folio::ir::Cluster {
            text_start: index,
            text_end: index + 1,
            glyph_start: index,
            glyph_end: index + 1,
        });
    }
    Some(ofdbox_folio::ir::GlyphRun::new(
        text,
        run.glyphs.clone(),
        clusters,
    ))
}

/// Whether a character needs the glyph mapping (private use or the extractor's replacement).
#[allow(dead_code)]
fn needs_repair(c: char) -> bool {
    is_private_use(c) || c == '\u{FFFD}'
}

/// Whether a character is in a private use area (a glyph id that was never mapped to Unicode).
fn is_private_use(c: char) -> bool {
    matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD)
}

/// Glyph id to character, from the embedded font's Unicode `cmap`.
fn reverse_cmap(font: &ofdbox_folio::ir::FontAsset) -> HashMap<u32, char> {
    let mut map = HashMap::new();
    let Ok(face) = ttf_parser::Face::parse(font.data(), font.face_index()) else {
        return map;
    };
    let Some(cmap) = face.tables().cmap else {
        return map;
    };
    for subtable in cmap.subtables {
        if !subtable.is_unicode() {
            continue;
        }
        let mut codepoints = Vec::new();
        subtable.codepoints(|codepoint| codepoints.push(codepoint));
        for codepoint in codepoints {
            if codepoint < 0x20 {
                continue;
            }
            if let Some(glyph) = subtable.glyph_index(codepoint)
                && let Some(character) = char::from_u32(codepoint)
            {
                map.entry(glyph.0 as u32).or_insert(character);
            }
        }
    }
    map
}
/// Restrict a whole-document text range to one page, in that page's own coordinates.
fn local_range(
    layer: &ofdbox_folio::ir::TextLayer,
    range: &ofdbox_folio::ir::TextRange,
    page: usize,
) -> Option<ofdbox_folio::ir::TextRange> {
    let start = if range.start.page == page {
        range.start
    } else {
        ofdbox_folio::ir::TextPosition {
            page,
            item: 0,
            char_offset: 0,
        }
    };
    let end = if range.end.page == page {
        range.end
    } else {
        ofdbox_folio::ir::TextPosition {
            page,
            item: layer.items.len().saturating_sub(1) as u32,
            char_offset: layer
                .items
                .last()
                .map(|item| item.run.char_count() as u32)
                .unwrap_or(0),
        }
    };
    let local = ofdbox_folio::ir::TextRange { start, end };
    Some(local.normalized())
}

#[cfg(test)]
mod tests {
    use super::{FontMatchPolicy, ReaderSession, SharedFontProvider};
    use ofdbox_folio::ir::{FontProvider, FontRequest, Size};
    use std::collections::HashMap;
    use std::sync::Arc;

    #[test]
    fn relayout_runs_a_flow_document_again_from_the_saved_input() {
        // Markdown is the flow format that needs no package: its layout runs at open, which is
        // exactly the case a font injected afterwards has to be able to redo.
        let mut session = ReaderSession::default();
        let hints = super::OpenHints {
            format: Some(ofdbox_folio::ir::SourceFormat::Markdown),
            base_dir: None,
        };
        let count = session
            .open_bytes_with_hints(b"# Title\n\nSome body text.\n".to_vec(), None, hints)
            .expect("open markdown");
        assert!(count >= 1);

        // The page count may change once real metrics are available; what matters here is that
        // re-running the open succeeds from the stored input, twice, which is what a later font
        // or a settings change relies on.
        assert_eq!(session.relayout().expect("first relayout"), count);
        assert_eq!(session.relayout().expect("second relayout"), count);
    }

    #[test]
    fn provider_matches_alias_and_falls_back() {
        let provider = SharedFontProvider::new();
        let mut fonts = HashMap::new();
        fonts.insert(
            FontMatchPolicy::normalize("SimSun"),
            Arc::<[u8]>::from(&b"font"[..]),
        );
        provider.set_fonts(fonts);
        let mut provider = provider;

        let request = FontRequest {
            family_name: Some("宋体"),
            ..FontRequest::default()
        };
        assert!(provider.load(&request).expect("alias").is_some());

        // Disable system font resolution: otherwise unknown families fall back to a generic CJK font,
        // while this test only exercises the last step of "injected -> system -> fallback".
        if let Ok(mut state) = provider.state.lock() {
            state.system = None;
        }
        provider.set_fallback(Some(Arc::from(&b"fallback"[..])));
        let request = FontRequest {
            family_name: Some("UnknownFont"),
            ..FontRequest::default()
        };
        assert_eq!(
            provider.load(&request).expect("fallback").as_deref(),
            Some(&b"fallback"[..])
        );
    }

    #[test]
    fn page_plan_is_cached() {
        use ofdbox_folio::ir::{FixedDocument, Page, PageInfo, Rect, Rotation, Scene, Size};

        let mut document = FixedDocument::default();
        document.pages.push(Page::new(
            PageInfo {
                media_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                crop_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                rotation: Rotation::None,
                label: None,
            },
            Scene {
                size: Size::new(100.0, 80.0),
                ..Scene::default()
            },
        ));
        let bytes = ofdbox_folio::ofd::write_fixed(
            &document,
            &ofdbox_folio::ofd::OfdWriteOptions::default(),
        )
        .expect("write ofd");
        let mut reader = super::ReaderDocument::open_bytes(bytes).expect("open ofd");
        let first = reader.page_plan(0).expect("first plan");
        let second = reader.page_plan(0).expect("second plan");
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(first.size, Size::new(100.0, 80.0));
    }

    #[test]
    fn reports_broken_mask_as_render_diagnostic() {
        use ofdbox_folio::ir::{
            DiagnosticCode, Element, FixedDocument, Group, ImageAsset, ImageElement, ImageFormat,
            Matrix, Page, PageInfo, Rect, ResourceStore, Rotation, Scene,
        };

        // A 1x1 PNG with an undecodable JBIG2 mask.
        let mut png_bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png_bytes, 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("png header");
            writer
                .write_image_data(&[200, 30, 30, 255])
                .expect("png data");
        }

        let mut store = ResourceStore::new();
        let mask_id = store.add_image(ImageAsset::new(
            ImageFormat::Jbig2,
            Arc::from(&b"not-a-jbig2"[..]),
            1,
            1,
        ));
        let mask = store.image(mask_id).cloned().expect("mask");
        let image_id = store.add_image(
            ImageAsset::new(ImageFormat::Png, Arc::from(png_bytes), 1, 1).with_mask(mask),
        );
        let image = store.image(image_id).cloned().expect("image");

        let mut document = FixedDocument::default();
        document.pages.push(Page::new(
            PageInfo {
                media_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                crop_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                rotation: Rotation::None,
                label: None,
            },
            Scene {
                size: Size::new(100.0, 80.0),
                root: Group {
                    children: vec![Element::Image(ImageElement {
                        image,
                        rect: Rect::new(10.0, 10.0, 20.0, 20.0),
                        transform: Matrix::IDENTITY,
                        alpha: 1.0,
                    })],
                    ..Group::default()
                },
                diagnostics: Vec::new(),
            },
        ));
        let bytes = ofdbox_folio::ofd::write_fixed(
            &document,
            &ofdbox_folio::ofd::OfdWriteOptions::default(),
        )
        .expect("ofd");

        let mut reader = super::ReaderDocument::open_bytes(bytes).expect("open ofd");
        let rendered = reader.render_page(0, 96.0).expect("render");
        assert_eq!(
            rendered.diagnostics.len(),
            1,
            "diagnostics: {:?}",
            rendered.diagnostics
        );
        assert_eq!(rendered.diagnostics[0].code, DiagnosticCode::Image);
        assert!(rendered.png.starts_with(b"\x89PNG"));
    }

    #[test]
    fn exposes_document_outline() {
        use ofdbox_folio::ir::{
            Destination, FixedDocument, Group, Page, PageInfo, Point, Rect, Rotation, Scene, Size,
        };

        let page = || {
            Page::new(
                PageInfo {
                    media_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                    crop_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                    rotation: Rotation::None,
                    label: None,
                },
                Scene {
                    size: Size::new(100.0, 80.0),
                    root: Group::default(),
                    diagnostics: Vec::new(),
                },
            )
        };
        let mut document = FixedDocument::default();
        document.pages.push(page());
        document.pages.push(page());
        document.outline.push(super::OutlineItem {
            title: "Chapter 1".to_owned(),
            destination: Destination {
                page: 1,
                point: Point::new(0.0, 0.0),
            },
            children: Vec::new(),
        });
        let bytes = ofdbox_folio::ofd::write_fixed(
            &document,
            &ofdbox_folio::ofd::OfdWriteOptions::default(),
        )
        .expect("ofd");

        let reader = super::ReaderDocument::open_bytes(bytes).expect("open ofd");
        assert_eq!(reader.outline().len(), 1);
        assert_eq!(reader.outline()[0].title, "Chapter 1");
        assert_eq!(reader.outline()[0].destination.page, 1);
    }

    #[test]
    fn opens_pdf_content() {
        use ofdbox_folio::ir::{FixedDocument, Page, PageInfo, Rect, Rotation, Scene};
        let mut document = FixedDocument::default();
        document.pages.push(Page::new(
            PageInfo {
                media_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                crop_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                rotation: Rotation::None,
                label: None,
            },
            Scene {
                size: Size::new(100.0, 80.0),
                ..Scene::default()
            },
        ));
        let bytes =
            ofdbox_folio::pdf::write_fixed(&document, &ofdbox_folio::pdf::PdfOptions::default())
                .expect("pdf");
        let mut reader = super::ReaderDocument::open_bytes(bytes).expect("open pdf");
        assert_eq!(reader.page_count(), 1);
        let rendered = reader.render_page(0, 96.0).expect("render");
        assert!(rendered.png.starts_with(b"\x89PNG"));
    }

    #[cfg(windows)]
    #[test]
    fn selects_text_by_drag() {
        use ofdbox_folio::ir::{
            Cluster, Element, FixedDocument, FontAsset, Glyph, GlyphRun, Group, Matrix, Page,
            PageInfo, Paint, Rect, Rgba, Rotation, Scene, TextElement,
        };
        use std::sync::Arc;

        let Ok(bytes) = std::fs::read("C:/Windows/Fonts/arial.ttf") else {
            return;
        };
        let Ok(face) = ttf_parser::Face::parse(&bytes, 0) else {
            return;
        };
        let Some(id) = face.glyph_index('A') else {
            return;
        };
        let font = Arc::new(FontAsset::new(Arc::from(bytes), 0).with_family("Arial"));
        let run = Arc::new(GlyphRun::new(
            "AA".to_owned(),
            vec![
                Glyph {
                    id: u32::from(id.0),
                    x: 0.0,
                    y: 0.0,
                    advance: 8.0,
                },
                Glyph {
                    id: u32::from(id.0),
                    x: 8.0,
                    y: 0.0,
                    advance: 8.0,
                },
            ],
            vec![
                Cluster {
                    text_start: 0,
                    text_end: 1,
                    glyph_start: 0,
                    glyph_end: 1,
                },
                Cluster {
                    text_start: 1,
                    text_end: 2,
                    glyph_start: 1,
                    glyph_end: 2,
                },
            ],
        ));
        let mut scene = Scene {
            size: Size::new(100.0, 80.0),
            ..Scene::default()
        };
        scene.root = Group {
            children: vec![Element::Text(TextElement {
                font,
                font_size: 10.0,
                transform: Matrix::IDENTITY,
                run,
                fill: Some(Paint::Color(Rgba::BLACK)),
                stroke: None,
            })],
            ..Group::default()
        };
        let mut document = FixedDocument::default();
        document.pages.push(Page::new(
            PageInfo {
                media_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                crop_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                rotation: Rotation::None,
                label: None,
            },
            scene,
        ));
        let bytes =
            ofdbox_folio::pdf::write_fixed(&document, &ofdbox_folio::pdf::PdfOptions::default())
                .expect("pdf");
        let mut reader = super::ReaderDocument::open_bytes(bytes).expect("open pdf");

        // Both glyphs start at the page origin; a 10pt glyph is about 2.5 mm tall.
        let start = reader
            .hit_test(0, 1.0, 1.5)
            .expect("hit")
            .expect("first glyph");
        assert_eq!(start.char_offset, 0);
        let end = reader
            .hit_test(0, 10.0, 1.5)
            .expect("hit")
            .expect("second glyph");
        assert!(end.item >= 1, "end = {end:?}");

        let text = reader.selection_text_between(start, end).expect("text");
        assert!(text.contains('A'), "text = {text:?}");
        let rects = reader.selection_rects_between(start, end).expect("rects");
        assert!(!rects.is_empty());
        assert_eq!(rects[0].0, 0);
        assert!(!rects[0].1.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn searches_pdf_text() {
        use ofdbox_folio::ir::{
            Cluster, Element, FixedDocument, FontAsset, Glyph, GlyphRun, Group, Matrix, Page,
            PageInfo, Paint, Rect, Rgba, Rotation, Scene, TextElement,
        };
        use std::sync::Arc;

        let Ok(bytes) = std::fs::read("C:/Windows/Fonts/arial.ttf") else {
            return;
        };
        let Ok(face) = ttf_parser::Face::parse(&bytes, 0) else {
            return;
        };
        let Some(glyph) = face.glyph_index('A') else {
            return;
        };
        let font = Arc::new(FontAsset::new(Arc::from(bytes), 0).with_family("Arial"));
        let run = Arc::new(GlyphRun::new(
            "A".to_owned(),
            vec![Glyph {
                id: u32::from(glyph.0),
                x: 0.0,
                y: 0.0,
                advance: 8.0,
            }],
            vec![Cluster {
                text_start: 0,
                text_end: 1,
                glyph_start: 0,
                glyph_end: 1,
            }],
        ));
        let mut scene = Scene {
            size: Size::new(100.0, 80.0),
            ..Scene::default()
        };
        scene.root = Group {
            children: vec![Element::Text(TextElement {
                font,
                font_size: 10.0,
                transform: Matrix::IDENTITY,
                run,
                fill: Some(Paint::Color(Rgba::BLACK)),
                stroke: None,
            })],
            ..Group::default()
        };
        let mut document = FixedDocument::default();
        document.pages.push(Page::new(
            PageInfo {
                media_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                crop_box: Rect::new(0.0, 0.0, 100.0, 80.0),
                rotation: Rotation::None,
                label: None,
            },
            scene,
        ));
        let pdf =
            ofdbox_folio::pdf::write_fixed(&document, &ofdbox_folio::pdf::PdfOptions::default())
                .expect("pdf");
        let mut reader = super::ReaderDocument::open_bytes(pdf).expect("open pdf");
        assert_eq!(reader.page_text(0).expect("text").trim(), "A");
        assert_eq!(reader.search("A").expect("search").len(), 1);
    }
}
