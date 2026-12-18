//! Browser engine port.
//!
//! A thin `wasm-bindgen` surface over [`ofdbox_reader_view::TileSource`]: the UI asks for
//! metadata and pixels, and the display core does the rest. No PNG encoding happens here;
//! tiles are handed to JavaScript as raw RGBA and the worker turns them into `ImageBitmap`s
//! (see `docs/mobile-web-stack.md` §4.1).
//!
//! Object shapes returned to JavaScript (plain objects, no serde):
//!
//! ```text
//! DocInfo      { name, pageCount, pageSizesMm: [[w, h], …], outline: [OutlineItem], hasMissingFonts }
//! OutlineItem  { title, page, depth, children: [OutlineItem] }
//! Bitmap       { width, height, data: Uint8Array }   // RGBA8, straight alpha
//! SearchHit    { page, count, rects: [[x, y, w, h], …] }   // page millimetres
//! Stats        { pages, tileCount, tileBytes, generation }
//! ```

use js_sys::{Array, Object, Reflect, Uint8Array};
use ofdbox_reader_core::{AttachmentId, AttachmentInfo};
use ofdbox_reader_view::{TileSource, TileSourceError};
use std::sync::Arc;
use wasm_bindgen::prelude::*;

/// Default tile cache budget in MiB.
const DEFAULT_TILE_BUDGET_MB: usize = 32;

/// Installs a readable panic hook once the module is instantiated.
#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
}

/// One open document plus its render caches.
#[wasm_bindgen]
pub struct Engine {
    source: TileSource,
    budget_bytes: usize,
    /// Local fonts injected from JavaScript; applied on the next `open`.
    fonts: Vec<(String, Arc<[u8]>)>,
    /// Face used when a document names a font that is not embedded and not provided.
    fallback: Option<Arc<[u8]>>,
    /// Name of the open document, so a re-layout can report it back.
    name: String,
}

#[wasm_bindgen]
impl Engine {
    /// Create an engine with a tile cache budget in MiB (default 32).
    #[wasm_bindgen(constructor)]
    pub fn new(tile_budget_mb: Option<f64>) -> Engine {
        let mb = tile_budget_mb
            .filter(|value| value.is_finite() && *value > 0.0)
            .map(|value| value as usize)
            .unwrap_or(DEFAULT_TILE_BUDGET_MB)
            .max(4);
        let budget_bytes = mb * 1024 * 1024;
        Engine {
            source: TileSource::new(budget_bytes),
            budget_bytes,
            fonts: Vec::new(),
            fallback: None,
            name: String::new(),
        }
    }

    /// Provide local font faces before opening a document.
    ///
    /// `fonts` is an array of `{ name, bytes }`: `name` is the family/file name the document
    /// refers to, `bytes` a `Uint8Array` of the font program (TTF/OTF/TTC). The face whose name
    /// contains "song" (or the first one) is used as the fallback for unresolved families.
    #[wasm_bindgen(js_name = setFonts)]
    pub fn set_fonts(&mut self, fonts: JsValue) -> Result<(), JsValue> {
        let array = Array::from(&fonts);
        let mut collected: Vec<(String, Arc<[u8]>)> = Vec::with_capacity(array.length() as usize);
        for index in 0..array.length() {
            let entry = array.get(index);
            let name = Reflect::get(&entry, &JsValue::from_str("name"))
                .ok()
                .and_then(|value| value.as_string())
                .ok_or_else(|| js_error("font entry is missing 'name'"))?;
            let bytes = Reflect::get(&entry, &JsValue::from_str("bytes"))
                .ok()
                .and_then(|value| value.dyn_into::<Uint8Array>().ok())
                .ok_or_else(|| js_error("font entry is missing 'bytes'"))?;
            collected.push((name, Arc::from(bytes.to_vec())));
        }
        self.fallback = collected
            .iter()
            .find(|(name, _)| name.to_ascii_lowercase().contains("song"))
            .map(|(_, bytes)| Arc::clone(bytes))
            .or_else(|| collected.first().map(|(_, bytes)| Arc::clone(bytes)));
        self.fonts = collected;
        Ok(())
    }

    /// Register font faces on the *open* document and repaint.
    ///
    /// The document is not parsed again: the session installs the faces, and a flow document
    /// (DOCX, PPTX, Markdown) is laid out again because its pages were built against the fonts that
    /// existed at open. Returns the new generation, which the caller needs to re-request tiles,
    /// and the page count, which a re-layout can change.
    #[wasm_bindgen(js_name = applyFonts)]
    pub fn apply_fonts(&mut self, fonts: JsValue) -> Result<JsValue, JsValue> {
        let array = Array::from(&fonts);
        let mut collected: Vec<(String, Arc<[u8]>)> = Vec::with_capacity(array.length() as usize);
        for index in 0..array.length() {
            let entry = array.get(index);
            let name = Reflect::get(&entry, &JsValue::from_str("name"))
                .ok()
                .and_then(|value| value.as_string())
                .ok_or_else(|| js_error("font entry is missing 'name'"))?;
            let bytes = Reflect::get(&entry, &JsValue::from_str("bytes"))
                .ok()
                .and_then(|value| value.dyn_into::<Uint8Array>().ok())
                .ok_or_else(|| js_error("font entry is missing 'bytes'"))?;
            collected.push((name, Arc::from(bytes.to_vec())));
        }
        // Keep the engine state in sync, so a later reopen does not lose the faces.
        self.fallback = collected
            .iter()
            .find(|(name, _)| name.to_ascii_lowercase().contains("song"))
            .map(|(_, bytes)| Arc::clone(bytes))
            .or_else(|| collected.first().map(|(_, bytes)| Arc::clone(bytes)));
        let fallback = self.fallback.clone();
        self.fonts = collected.clone();
        // Before a document is open these faces are only remembered: `open` hands them to the
        // session so the layout runs once, against the final font chain, instead of placing the
        // pages with placeholder metrics and moving everything afterwards.
        if !self.source.core().is_open() {
            let result = Object::new();
            set(
                &result,
                "generation",
                JsValue::from_f64(self.source.core().generation() as f64),
            );
            set(&result, "info", JsValue::NULL);
            return Ok(result.into());
        }
        {
            let session = self.source.core_mut().session_mut();
            session
                .set_local_fonts_shared(collected)
                .map_err(|error| js_error(error.to_string()))?;
            // The family map only matches by name; a document that asks for something nobody
            // provides still needs the fallback face, or it renders no text at all.
            if let Some(bytes) = fallback {
                session
                    .set_fallback_font_shared(bytes)
                    .map_err(|error| js_error(error.to_string()))?;
            }
            // A flow document was laid out against whatever fonts existed at open - usually none
            // on the web - so the pages it holds are placeholders. Lay it out again now that the
            // faces are here; paged formats return their current count untouched.
            session
                .relayout()
                .map_err(|error| js_error(error.to_string()))?;
        }
        self.source.invalidate();
        // The page grid is a cached slice: after a re-layout it still holds the old pages, so
        // `pageCount()` and the DocInfo returned below would disagree.
        let page_count = self
            .source
            .core_mut()
            .refresh_pages()
            .map_err(|error| js_error(error.to_string()))?;
        // The re-layout can change the page count and the page sizes, so the caller gets the
        // whole `DocInfo` back rather than a count it cannot turn into a layout.
        let result = Object::new();
        set(
            &result,
            "generation",
            JsValue::from_f64(self.source.core().generation() as f64),
        );
        set(
            &result,
            "info",
            self.doc_info(&self.name, page_count).into(),
        );
        Ok(result.into())
    }

    /// Open a document from bytes; returns the `DocInfo` object.
    ///
    /// `password` unlocks encrypted documents; the error thrown for a document that needs one
    /// carries `code = "password"` (or `"password-invalid"` when it was wrong).
    #[wasm_bindgen]
    pub fn open(
        &mut self,
        name: String,
        bytes: &[u8],
        password: Option<String>,
    ) -> Result<JsValue, JsValue> {
        let password = password.as_deref();
        self.name = name.clone();
        let count = if is_markdown(&name) {
            let hints = ofdbox_reader_view::OpenHints {
                format: Some(ofdbox_reader_view::SourceFormat::Markdown),
                base_dir: None,
            };
            self.source
                .open_bytes_with_hints_and_fonts(
                    bytes.to_vec(),
                    password,
                    hints,
                    self.fonts.clone(),
                    self.fallback.clone(),
                )
                .map_err(open_error)?
        } else if self.fonts.is_empty() && password.is_none() {
            self.source.open_bytes(bytes.to_vec()).map_err(open_error)?
        } else {
            self.source
                .open_bytes_with_hints_and_fonts(
                    bytes.to_vec(),
                    password,
                    ofdbox_reader_view::OpenHints::default(),
                    self.fonts.clone(),
                    self.fallback.clone(),
                )
                .map_err(open_error)?
        };
        let info = self.doc_info(&name, count);
        Ok(info.into())
    }

    /// `DocInfo` of the open document, as the JavaScript side expects it.
    fn doc_info(&self, name: &str, count: usize) -> Object {
        let info = Object::new();
        set(&info, "name", JsValue::from_str(name));
        set(&info, "pageCount", JsValue::from_f64(count as f64));
        set(
            &info,
            "hasMissingFonts",
            JsValue::from_bool(self.source.core().session().has_missing_fonts()),
        );

        let sizes = Array::new();
        for (width, height) in self.source.core().page_sizes() {
            let pair = Array::new();
            pair.push(&JsValue::from_f64(*width));
            pair.push(&JsValue::from_f64(*height));
            sizes.push(&pair);
        }
        set(&info, "pageSizesMm", sizes.into());
        set(
            &info,
            "outline",
            outline_array(self.source.core().session().outline()).into(),
        );
        info
    }

    /// Number of pages in the open document.
    #[wasm_bindgen(js_name = pageCount)]
    pub fn page_count(&self) -> usize {
        self.source.core().page_sizes().len()
    }

    /// Content generation; changes on open, re-layout and font updates.
    #[wasm_bindgen]
    pub fn generation(&self) -> f64 {
        self.source.core().generation() as f64
    }

    /// Scene compaction preset (`off` | `safe` | `balanced` | `aggressive`).
    ///
    /// Compaction changes the scene the tiles are rasterized from, so the tile cache is cleared
    /// and the content generation bumped; the caller must reload its tiles.
    #[wasm_bindgen(js_name = setCompactLevel)]
    pub fn set_compact_level(&mut self, level: &str) -> Result<f64, JsValue> {
        let compact = parse_compact_level(level)?;
        self.source.set_compact_level(compact);
        let generation = self.source.core().generation() + 1;
        self.source.set_generation(generation);
        Ok(generation as f64)
    }

    /// Rendering backend; the wasm build only ships the CPU rasterizer.
    #[wasm_bindgen(js_name = backend)]
    pub fn backend(&self) -> String {
        "cpu".to_owned()
    }

    /// Names of the fonts that built pages reported as missing, as a JS string array.
    ///
    /// The list fills up as pages are built, so it is polled after the first tiles arrive.
    #[wasm_bindgen(js_name = missingFonts)]
    pub fn missing_fonts(&self) -> Array {
        let names = self.source.core().missing_fonts();
        let result = Array::new_with_length(names.len() as u32);
        for (index, name) in names.iter().enumerate() {
            result.set(index as u32, JsValue::from_str(name));
        }
        result
    }

    /// RGBA8 pixels of one tile, or `null` when the tile is out of range or stale.
    #[wasm_bindgen]
    pub fn tile(
        &mut self,
        page: u32,
        dpi: u32,
        col: u32,
        row: u32,
        generation: f64,
    ) -> Result<Option<JsValue>, JsValue> {
        let key = ofdbox_reader_view::TileKey::new(page as usize, dpi, col, row);
        let image = self
            .source
            .tile_rgba(key, generation as u64)
            .map_err(js_error)?;
        Ok(image.map(|image| bitmap_object(image.width, image.height, &image.data)))
    }

    /// PNG bytes of one tile, or `null` when the tile is out of range or stale.
    ///
    /// The browser decodes this directly, so the readback never copies a megabyte of pixels
    /// into JavaScript the way the RGBA entry point does.
    #[wasm_bindgen(js_name = tilePng)]
    pub fn tile_png(
        &mut self,
        page: u32,
        dpi: u32,
        col: u32,
        row: u32,
        generation: f64,
    ) -> Result<Option<Vec<u8>>, JsValue> {
        let key = ofdbox_reader_view::TileKey::new(page as usize, dpi, col, row);
        let bytes = self
            .source
            .tile_png(key, generation as u64)
            .map_err(js_error)?;
        Ok(bytes)
    }

    /// RGBA8 thumbnail whose longest edge is `max_dimension` device pixels.
    #[wasm_bindgen]
    pub fn thumbnail(&mut self, page: usize, max_dimension: u32) -> Result<JsValue, JsValue> {
        let image = self
            .source
            .thumbnail(page, max_dimension)
            .map_err(js_error)?;
        Ok(bitmap_object(image.width, image.height, &image.data))
    }

    /// Whole page at `dpi`, for the low-zoom fast path.
    #[wasm_bindgen(js_name = renderPage)]
    pub fn render_page(&mut self, page: usize, dpi: f64) -> Result<JsValue, JsValue> {
        let image = self.source.render_page(page, dpi).map_err(js_error)?;
        Ok(bitmap_object(image.width, image.height, &image.data))
    }

    /// Document outline, nested as `children` arrays.
    #[wasm_bindgen]
    pub fn outline(&self) -> JsValue {
        outline_array(self.source.core().session().outline()).into()
    }

    /// Document attachments as `{ id, name, format, size }` objects.
    #[wasm_bindgen]
    pub fn attachments(&self) -> JsValue {
        attachments_array(self.source.core().session().attachments()).into()
    }

    /// Attachment content by id.
    #[wasm_bindgen(js_name = attachmentBytes)]
    pub fn attachment_bytes(&mut self, id: f64) -> Result<Vec<u8>, JsValue> {
        let id = attachment_id(id)?;
        self.source
            .core_mut()
            .session_mut()
            .attachment_bytes(id)
            .map_err(js_error)
    }

    /// Search, grouped per page with highlight rectangles in page millimetres.
    #[wasm_bindgen]
    pub fn search(&mut self, query: String) -> Result<JsValue, JsValue> {
        let (_, overlays) = self
            .source
            .core_mut()
            .search_with_highlights(&query)
            .map_err(js_error)?;

        let mut pages: Vec<(usize, Vec<[f64; 4]>)> = Vec::new();
        for overlay in overlays {
            let rects: Vec<[f64; 4]> = overlay
                .rects
                .iter()
                .map(|rect| [rect.x, rect.y, rect.width, rect.height])
                .collect();
            match pages.last_mut() {
                Some((page, collected)) if *page == overlay.page => collected.extend(rects),
                _ => pages.push((overlay.page, rects)),
            }
        }

        let result = Array::new();
        for (page, rects) in pages {
            let hit = Object::new();
            set(&hit, "page", JsValue::from_f64(page as f64));
            set(&hit, "count", JsValue::from_f64(rects.len() as f64));
            let rect_array = Array::new();
            for rect in rects {
                let values = Array::new();
                for value in rect {
                    values.push(&JsValue::from_f64(value));
                }
                rect_array.push(&values);
            }
            set(&hit, "rects", rect_array.into());
            result.push(&hit);
        }
        Ok(result.into())
    }

    /// Text position at a page point (millimetres); `null` when there is no text there.
    #[wasm_bindgen(js_name = hitTest)]
    pub fn hit_test(&mut self, page: u32, x: f64, y: f64) -> Result<JsValue, JsValue> {
        let position = self
            .source
            .hit_test(page as usize, x, y)
            .map_err(js_error)?;
        let Some(position) = position else {
            return Ok(JsValue::NULL);
        };
        let result = Object::new();
        set(&result, "page", JsValue::from_f64(position.page as f64));
        set(&result, "item", JsValue::from_f64(position.item as f64));
        set(
            &result,
            "charOffset",
            JsValue::from_f64(position.char_offset as f64),
        );
        Ok(result.into())
    }

    /// Selected text and highlight rectangles between two text positions.
    #[wasm_bindgen(js_name = selection)]
    pub fn selection(&mut self, anchor: JsValue, focus: JsValue) -> Result<JsValue, JsValue> {
        let parse = |value: &JsValue| -> Result<ofdbox_reader_view::TextPosition, JsValue> {
            let page = get_number(value, "page")? as usize;
            let item = get_number(value, "item")? as u32;
            let char_offset = get_number(value, "charOffset")? as u32;
            Ok(ofdbox_reader_view::TextPosition {
                page,
                item,
                char_offset,
            })
        };
        let result = self
            .source
            .selection(parse(&anchor)?, parse(&focus)?)
            .map_err(js_error)?;

        let payload = Object::new();
        set(&payload, "text", JsValue::from_str(&result.text));
        let pages = Array::new();
        for (page, rects) in result.rects {
            let entry = Object::new();
            set(&entry, "page", JsValue::from_f64(page as f64));
            let values = Array::new();
            for rect in rects {
                let array = Array::new();
                for value in rect {
                    array.push(&JsValue::from_f64(value));
                }
                values.push(&array);
            }
            set(&entry, "rects", values.into());
            pages.push(&entry);
        }
        set(&payload, "rects", pages.into());
        Ok(payload.into())
    }

    /// Cache counters, for the bench page and the status bar.
    #[wasm_bindgen]
    pub fn stats(&self) -> JsValue {
        let stats = Object::new();
        set(
            &stats,
            "pages",
            JsValue::from_f64(self.source.core().page_sizes().len() as f64),
        );
        set(
            &stats,
            "tileCount",
            JsValue::from_f64(self.source.cache().len() as f64),
        );
        set(
            &stats,
            "tileBytes",
            JsValue::from_f64(self.source.cache().bytes() as f64),
        );
        set(
            &stats,
            "generation",
            JsValue::from_f64(self.source.core().generation() as f64),
        );
        stats.into()
    }

    /// Release the open document and its caches.
    #[wasm_bindgen]
    pub fn close(&mut self) {
        self.source = TileSource::new(self.budget_bytes);
    }
}

fn is_markdown(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

fn bitmap_object(width: u32, height: u32, data: &[u8]) -> JsValue {
    let object = Object::new();
    set(&object, "width", JsValue::from_f64(width as f64));
    set(&object, "height", JsValue::from_f64(height as f64));
    set(&object, "data", Uint8Array::from(data).into());
    object.into()
}

fn outline_array(items: &[ofdbox_folio::ir::OutlineItem]) -> Array {
    let array = Array::new();
    for item in items {
        let node = Object::new();
        set(&node, "title", JsValue::from_str(&item.title));
        set(
            &node,
            "page",
            JsValue::from_f64(item.destination.page as f64),
        );
        set(&node, "depth", JsValue::from_f64(0.0));
        set(&node, "children", outline_array(&item.children).into());
        array.push(&node);
    }
    array
}

fn attachments_array(items: &[AttachmentInfo]) -> Array {
    let array = Array::new();
    for item in items {
        let node = Object::new();
        set(&node, "id", JsValue::from_f64(item.id.get() as f64));
        set(&node, "name", JsValue::from_str(&item.name));
        set(
            &node,
            "format",
            item.format
                .as_deref()
                .map_or(JsValue::NULL, JsValue::from_str),
        );
        set(&node, "size", JsValue::from_f64(item.size as f64));
        array.push(&node);
    }
    array
}

fn attachment_id(value: f64) -> Result<AttachmentId, JsValue> {
    if value.is_finite() && value.fract() == 0.0 && value >= 1.0 && value <= u64::MAX as f64 {
        Ok(AttachmentId::new(value as u64))
    } else {
        Err(js_error(format!("invalid attachment id: {value}")))
    }
}

fn get_number(value: &JsValue, key: &str) -> Result<f64, JsValue> {
    Reflect::get(value, &JsValue::from_str(key))
        .ok()
        .and_then(|field| field.as_f64())
        .ok_or_else(|| js_error(format!("text position is missing '{key}'")))
}

fn set(object: &Object, key: &str, value: JsValue) {
    let _ = Reflect::set(object, &JsValue::from_str(key), &value);
}

fn parse_compact_level(level: &str) -> Result<ofdbox_reader_view::CompactLevel, JsValue> {
    use ofdbox_reader_view::CompactLevel;
    match level {
        "off" => Ok(CompactLevel::Off),
        "safe" => Ok(CompactLevel::Safe),
        "balanced" => Ok(CompactLevel::Balanced),
        "aggressive" => Ok(CompactLevel::Aggressive),
        other => Err(js_error(format!("unknown compact level: {other}"))),
    }
}

fn js_error(error: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&error.to_string())
}

/// Structured open error: `{ code, message }`, so the UI can tell a locked document from a
/// broken one instead of matching on message text.
fn open_error(error: TileSourceError) -> JsValue {
    let code = match &error {
        TileSourceError::View(view) if view.is_password_required() => "password",
        TileSourceError::View(view) if view.is_password_incorrect() => "password-invalid",
        TileSourceError::View(_) => "format",
        _ => "engine",
    };
    let object = Object::new();
    set(&object, "code", JsValue::from_str(code));
    set(&object, "message", JsValue::from_str(&error.to_string()));
    object.into()
}
