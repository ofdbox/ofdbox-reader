//! User configuration: decoded-resource budgets and cache retention limits.
//!
//! Values are read from `%APPDATA%\ofdbox-reader\config.ini` (or the path in
//! `OFDBOX_CONFIG`) and can be overridden per value through environment variables.
//! The file is a simple `key = value` list; `#` and `;` start comments.

use std::path::PathBuf;

const MB: u64 = 1024 * 1024;

/// Memory-related knobs for the renderer and its caches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryConfig {
    /// Budget for pages cached by the document engine, in MB.
    pub page_cache_mb: u64,
    /// Process-wide budget for decoded images (preview, tiles, thumbnails), in MB.
    pub image_cache_mb: u64,
    /// Budget for GPU tile textures in the page view, in MB.
    pub tile_cache_mb: u64,
    /// Whole-page previews kept on each side of the current page.
    pub preview_pages: usize,
    /// Decoded scenes kept on each side of the current page.
    pub scene_pages: u32,
    /// Extra thumbnail rows kept decoded above and below the sidebar viewport.
    pub thumbnail_buffer_rows: usize,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            page_cache_mb: 64,
            image_cache_mb: 256,
            tile_cache_mb: 48,
            preview_pages: 1,
            scene_pages: 1,
            thumbnail_buffer_rows: 8,
        }
    }
}

impl MemoryConfig {
    /// Page cache budget in bytes.
    pub fn page_cache_bytes(&self) -> usize {
        (self.page_cache_mb * MB) as usize
    }

    /// Decoded-image budget in bytes.
    pub fn image_cache_bytes(&self) -> u64 {
        self.image_cache_mb * MB
    }

    /// GPU tile texture budget in bytes.
    pub fn tile_cache_bytes(&self) -> usize {
        (self.tile_cache_mb * MB) as usize
    }

    /// Loads the configuration from the config file and environment overrides.
    pub fn load() -> Self {
        let mut config = Self::default();
        if let Some(path) = config_path()
            && let Ok(text) = std::fs::read_to_string(path)
        {
            config.apply_text(&text);
        }
        config.apply_environment();
        config.clamp();
        config
    }

    /// Applies `key = value` lines from the configuration file.
    fn apply_text(&mut self, text: &str) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let Ok(value) = value.trim().parse::<u64>() else {
                continue;
            };
            match key.as_str() {
                "page_cache_mb" => self.page_cache_mb = value,
                "image_cache_mb" => self.image_cache_mb = value,
                "tile_cache_mb" => self.tile_cache_mb = value,
                "preview_pages" => self.preview_pages = value as usize,
                "scene_pages" => self.scene_pages = value as u32,
                "thumbnail_buffer_rows" => self.thumbnail_buffer_rows = value as usize,
                _ => {}
            }
        }
    }

    /// Applies `OFDBOX_*` environment overrides on top of the file values.
    fn apply_environment(&mut self) {
        let read = |name: &str| {
            std::env::var(name)
                .ok()
                .and_then(|value| value.trim().parse::<u64>().ok())
        };
        if let Some(value) = read("OFDBOX_PAGE_CACHE_MB") {
            self.page_cache_mb = value;
        }
        if let Some(value) = read("OFDBOX_IMAGE_CACHE_MB") {
            self.image_cache_mb = value;
        }
        if let Some(value) = read("OFDBOX_TILE_CACHE_MB") {
            self.tile_cache_mb = value;
        }
        if let Some(value) = read("OFDBOX_PREVIEW_PAGES") {
            self.preview_pages = value as usize;
        }
        if let Some(value) = read("OFDBOX_SCENE_PAGES") {
            self.scene_pages = value as u32;
        }
        if let Some(value) = read("OFDBOX_THUMBNAIL_ROWS") {
            self.thumbnail_buffer_rows = value as usize;
        }
    }

    /// Keeps every value in a range the renderer can honour.
    fn clamp(&mut self) {
        self.page_cache_mb = self.page_cache_mb.clamp(8, 1024);
        self.image_cache_mb = self.image_cache_mb.clamp(32, 4096);
        self.tile_cache_mb = self.tile_cache_mb.clamp(8, 512);
        self.preview_pages = self.preview_pages.min(3);
        self.scene_pages = self.scene_pages.min(4);
        self.thumbnail_buffer_rows = self.thumbnail_buffer_rows.clamp(2, 32);
    }
}

/// Path of the configuration file, if a user configuration directory is available.
pub fn config_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("OFDBOX_CONFIG") {
        return Some(PathBuf::from(path));
    }
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("ofdbox-reader").join("config.ini"))
}

#[cfg(test)]
mod tests {
    use super::MemoryConfig;

    #[test]
    fn defaults_match_the_documented_values() {
        let config = MemoryConfig::default();
        assert_eq!(config.page_cache_mb, 64);
        assert_eq!(config.image_cache_mb, 256);
        assert_eq!(config.tile_cache_mb, 48);
        assert_eq!(config.preview_pages, 1);
        assert_eq!(config.scene_pages, 1);
        assert_eq!(config.thumbnail_buffer_rows, 8);
        assert_eq!(config.tile_cache_bytes(), 48 * 1024 * 1024);
    }

    #[test]
    fn parses_ini_lines_and_ignores_junk() {
        let mut config = MemoryConfig::default();
        config.apply_text(
            "# comment\n\
             page_cache_mb = 32\n\
             image_cache_mb=128\n\
             ; another comment\n\
             tile_cache_mb = 24\n\
             preview_pages = 2\n\
             scene_pages = 3\n\
             thumbnail_buffer_rows = 4\n\
             unknown = 7\n\
             broken line\n",
        );
        assert_eq!(config.page_cache_mb, 32);
        assert_eq!(config.image_cache_mb, 128);
        assert_eq!(config.tile_cache_mb, 24);
        assert_eq!(config.preview_pages, 2);
        assert_eq!(config.scene_pages, 3);
        assert_eq!(config.thumbnail_buffer_rows, 4);
    }

    #[test]
    fn clamps_unsafe_values() {
        let mut config = MemoryConfig {
            page_cache_mb: 0,
            image_cache_mb: 1,
            tile_cache_mb: 9999,
            preview_pages: 50,
            scene_pages: 50,
            thumbnail_buffer_rows: 0,
        };
        config.clamp();
        assert_eq!(config.page_cache_mb, 8);
        assert_eq!(config.image_cache_mb, 32);
        assert_eq!(config.tile_cache_mb, 512);
        assert_eq!(config.preview_pages, 3);
        assert_eq!(config.scene_pages, 4);
        assert_eq!(config.thumbnail_buffer_rows, 2);
    }
}
