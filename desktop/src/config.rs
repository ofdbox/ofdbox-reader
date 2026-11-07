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

/// Preset memory strategy exposed in the settings dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryProfile {
    Low,
    Balanced,
    High,
}

impl MemoryProfile {
    /// All presets in display order.
    pub const ALL: [Self; 3] = [Self::Low, Self::Balanced, Self::High];

    /// Short label used by segmented controls.
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "低内存",
            Self::Balanced => "均衡",
            Self::High => "高性能",
        }
    }

    /// Configuration values for this preset.
    pub fn config(self) -> MemoryConfig {
        match self {
            Self::Low => MemoryConfig {
                page_cache_mb: 32,
                image_cache_mb: 128,
                tile_cache_mb: 24,
                preview_pages: 0,
                scene_pages: 0,
                thumbnail_buffer_rows: 4,
            },
            Self::Balanced => MemoryConfig::default(),
            Self::High => MemoryConfig {
                page_cache_mb: 128,
                image_cache_mb: 512,
                tile_cache_mb: 96,
                preview_pages: 2,
                scene_pages: 2,
                thumbnail_buffer_rows: 12,
            },
        }
    }

    /// One-line summary for the dialog helper text.
    pub fn summary(self) -> String {
        let config = self.config();
        format!(
            "：页面 {}MB · 图片 {}MB · 瓦片 {}MB（重启生效）",
            config.page_cache_mb, config.image_cache_mb, config.tile_cache_mb
        )
    }
}

/// One adjustable value in the custom memory section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryField {
    PageCache,
    ImageCache,
    TileCache,
    PreviewPages,
    ScenePages,
    ThumbnailRows,
}

impl MemoryField {
    /// All fields in display order.
    pub const ALL: [Self; 6] = [
        Self::PageCache,
        Self::ImageCache,
        Self::TileCache,
        Self::PreviewPages,
        Self::ScenePages,
        Self::ThumbnailRows,
    ];

    /// Row label.
    pub fn label(self) -> &'static str {
        match self {
            Self::PageCache => "页面缓存",
            Self::ImageCache => "图片预算",
            Self::TileCache => "瓦片预算",
            Self::PreviewPages => "预览页数",
            Self::ScenePages => "场景页数",
            Self::ThumbnailRows => "缩略图缓冲行",
        }
    }

    /// Current value formatted for the stepper.
    pub fn display(self, config: &MemoryConfig) -> String {
        match self {
            Self::PageCache => format!("{} MB", config.page_cache_mb),
            Self::ImageCache => format!("{} MB", config.image_cache_mb),
            Self::TileCache => format!("{} MB", config.tile_cache_mb),
            Self::PreviewPages => format!("± {} 页", config.preview_pages),
            Self::ScenePages => format!("± {} 页", config.scene_pages),
            Self::ThumbnailRows => format!("{} 行", config.thumbnail_buffer_rows),
        }
    }

    /// Applies a step (`+1` or `-1`) and clamps the value.
    pub fn adjust(self, config: &mut MemoryConfig, step: i32) {
        fn clamp_add(value: u64, delta: i64, minimum: u64, maximum: u64) -> u64 {
            (value as i64 + delta).clamp(minimum as i64, maximum as i64) as u64
        }
        let delta = i64::from(step);
        match self {
            Self::PageCache => {
                config.page_cache_mb = clamp_add(config.page_cache_mb, delta * 8, 8, 1024);
            }
            Self::ImageCache => {
                config.image_cache_mb = clamp_add(config.image_cache_mb, delta * 32, 32, 4096);
            }
            Self::TileCache => {
                config.tile_cache_mb = clamp_add(config.tile_cache_mb, delta * 8, 8, 512);
            }
            Self::PreviewPages => {
                config.preview_pages = clamp_add(config.preview_pages as u64, delta, 0, 3) as usize;
            }
            Self::ScenePages => {
                config.scene_pages = clamp_add(config.scene_pages as u64, delta, 0, 4) as u32;
            }
            Self::ThumbnailRows => {
                config.thumbnail_buffer_rows =
                    clamp_add(config.thumbnail_buffer_rows as u64, delta, 2, 32) as usize;
            }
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

    /// Returns the preset matching these values, or `None` for custom settings.
    pub fn profile(&self) -> Option<MemoryProfile> {
        MemoryProfile::ALL
            .into_iter()
            .find(|profile| profile.config() == *self)
    }

    /// Writes the current values to the configuration file.
    pub fn save(&self) -> std::io::Result<PathBuf> {
        let path = config_path().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no user configuration directory",
            )
        })?;
        self.save_to(&path)?;
        Ok(path)
    }

    fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = format!(
            "# OFDBox Reader configuration
\
             # Page cache of the document engine (MB)
\
             page_cache_mb = {}
\
             # Shared decoded-image budget for previews, tiles and thumbnails (MB)
\
             image_cache_mb = {}
\
             # GPU tile texture cache of the page view (MB)
\
             tile_cache_mb = {}
\
             # Whole-page previews kept on each side of the current page
\
             preview_pages = {}
\
             # Decoded scenes kept on each side of the current page
\
             scene_pages = {}
\
             # Extra thumbnail rows kept decoded above/below the sidebar viewport
\
             thumbnail_buffer_rows = {}
",
            self.page_cache_mb,
            self.image_cache_mb,
            self.tile_cache_mb,
            self.preview_pages,
            self.scene_pages,
            self.thumbnail_buffer_rows,
        );
        std::fs::write(path, text)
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
    fn profiles_map_to_expected_values() {
        use super::MemoryProfile;

        assert_eq!(MemoryProfile::Low.config().page_cache_mb, 32);
        assert_eq!(
            MemoryProfile::Balanced.config(),
            super::MemoryConfig::default()
        );
        assert_eq!(MemoryProfile::High.config().tile_cache_mb, 96);

        assert_eq!(
            MemoryProfile::Low.config().profile(),
            Some(MemoryProfile::Low)
        );
        assert_eq!(
            MemoryProfile::High.config().profile(),
            Some(MemoryProfile::High)
        );
        let custom = MemoryConfig {
            page_cache_mb: 40,
            ..MemoryConfig::default()
        };
        assert_eq!(custom.profile(), None);
    }

    #[test]
    fn memory_fields_step_and_clamp() {
        use super::MemoryField;

        let mut config = MemoryConfig::default();
        MemoryField::PageCache.adjust(&mut config, 1);
        assert_eq!(config.page_cache_mb, 72);
        MemoryField::PageCache.adjust(&mut config, -100);
        assert_eq!(config.page_cache_mb, 8);

        MemoryField::PreviewPages.adjust(&mut config, -1);
        assert_eq!(config.preview_pages, 0);
        MemoryField::PreviewPages.adjust(&mut config, 1);
        assert_eq!(config.preview_pages, 1);

        MemoryField::ThumbnailRows.adjust(&mut config, -100);
        assert_eq!(config.thumbnail_buffer_rows, 2);
    }

    #[test]
    fn saves_and_reloads_the_configuration() {
        use super::MemoryConfig;

        let config = MemoryConfig {
            page_cache_mb: 40,
            preview_pages: 2,
            ..MemoryConfig::default()
        };
        let path = std::env::temp_dir().join("ofdbox-reader-settings-test.ini");
        config.save_to(&path).expect("save");
        let text = std::fs::read_to_string(&path).expect("read");
        let mut loaded = MemoryConfig::default();
        loaded.apply_text(&text);
        assert_eq!(loaded.page_cache_mb, 40);
        assert_eq!(loaded.preview_pages, 2);
        let _ = std::fs::remove_file(path);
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
