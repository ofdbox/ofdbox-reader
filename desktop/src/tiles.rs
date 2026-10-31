//! Desktop tile service: exposes the display core through a custom protocol.
//!
//! The native process rasterizes; the webview fetches images via
//! `tile/{page}/{dpi}/{col}/{row}.png?g={generation}` (the real address on Windows is
//! `http://ofdbox.localhost/...`; see the protocol registration in `main.rs`) instead of
//! whole-page base64 data URLs. The UI only assembles `<img src>` from the frame plan;
//! caching and dirty regions are handled here.
//! Note: the handler runs on the webview event loop thread; cache hits cost almost nothing,
//! misses rasterize one tile on that thread (could later move to a worker thread).

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ofdbox_reader_view::{CompactLevel, TileSource, parse_tile_uri};

thread_local! {
    static TILES: RefCell<Option<Arc<RefCell<TileSource>>>> = const { RefCell::new(None) };
}

/// Each document gets its own generation range.
///
/// Tile URLs carry `?g={generation}` and browsers cache by URL (with immutable);
/// if every document counted from 1, opening a second document would hit the first one's cached images.
/// Each load switches to a new range; font injection and similar bump within the range.
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
const GENERATION_STRIDE: u64 = 1 << 16;

/// Initialize the tile service with a document; returns the page count.
///
/// Calling again replaces the current document.
pub fn install(bytes: Vec<u8>) -> Result<usize, String> {
    let mut source = TileSource::new(96 * 1024 * 1024);
    let pages = source
        .open_bytes(bytes)
        .map_err(|error| error.to_string())?;
    source.set_generation(NEXT_GENERATION.fetch_add(GENERATION_STRIDE, Ordering::Relaxed));
    TILES.with(|slot| {
        *slot.borrow_mut() = Some(Arc::new(RefCell::new(source)));
    });
    Ok(pages)
}

/// Set the scene compaction level; drops cached tiles and bumps the generation.
///
/// Returns the new generation when the level changed, so the UI can rebuild tile URLs.
pub fn set_compact_level(level: CompactLevel) -> Option<u64> {
    TILES.with(|slot| {
        let source = slot.borrow();
        let source = source.as_ref()?;
        let mut source = source.borrow_mut();
        if source.core().compact_level() == level {
            return None;
        }
        source.set_compact_level(level);
        let generation = NEXT_GENERATION.fetch_add(GENERATION_STRIDE, Ordering::Relaxed);
        source.set_generation(generation);
        Some(generation)
    })
}

/// Whether a document is loaded (tests and diagnostics).
#[allow(dead_code)]
pub fn is_ready() -> bool {
    TILES.with(|slot| slot.borrow().is_some())
}

/// Content generation of the current document (the `g=` in tile URLs).
///
/// The display core bumps it after opening or injecting fonts; the UI rebuilds tile URLs, so
/// old images neither hit the browser cache nor come back from the server.
pub fn generation() -> u64 {
    TILES.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|source| source.borrow().core().generation())
            .unwrap_or(0)
    })
}

/// Serve one tile request and return PNG bytes.
///
/// Returns `None` for unknown URLs, no document, or a generation mismatch (the caller answers 404).
pub fn serve(uri: &str) -> Option<Vec<u8>> {
    let (key, generation) = parse_tile_uri(uri)?;
    TILES.with(|slot| {
        let source = slot.borrow();
        let source = source.as_ref()?;
        let mut source = source.borrow_mut();
        source.tile_png_band(key, generation, 1).ok().flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a 100x80 mm single-page OFD so the test needs no external sample file.
    fn tiny_ofd() -> Vec<u8> {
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
        ofdbox_folio::ofd::write_fixed(&document, &ofdbox_folio::ofd::OfdWriteOptions::default())
            .expect("build OFD")
    }

    /// End-to-end check of "load document -> build URL -> protocol callback":
    /// including the `http://ofdbox.localhost/...` form Windows webviews actually request.
    #[test]
    fn tile_service_serves_installed_document() {
        // Without a document every request is 404.
        assert!(!is_ready());
        assert!(serve("ofdbox://tile/0/96/0/0.png?g=0").is_none());

        let pages = install(tiny_ofd()).expect("load document");
        assert_eq!(pages, 1);
        assert!(is_ready());

        let generation = generation();
        let url = format!("http://ofdbox.localhost/tile/0/96/0/0.png?g={generation}");
        let png = serve(&url).expect("should serve a tile");
        assert!(png.starts_with(b"\x89PNG"), "should return PNG");

        // A generation mismatch (stale content) returns None; the caller answers 404.
        let stale = format!(
            "http://ofdbox.localhost/tile/0/96/0/0.png?g={}",
            generation + 1
        );
        assert!(serve(&stale).is_none());

        // Out-of-range tiles also return None.
        let out_of_range = format!("http://ofdbox.localhost/tile/0/96/9/9.png?g={generation}");
        assert!(serve(&out_of_range).is_none());
    }
}
