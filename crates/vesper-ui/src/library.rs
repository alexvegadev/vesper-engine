use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tracing::{debug, warn};
use vesper_protocol::{
    DaemonStatus, TargetMonitor, VideoFit, WallpaperAssignment, WallpaperSource,
};

/// Keep the playback panel and the library in sync when targeting one display.
pub fn target_assignments<'a>(
    status: &'a DaemonStatus,
    target: &'a TargetMonitor,
) -> impl Iterator<Item = &'a WallpaperAssignment> {
    status.assignments.iter().filter(move |a| match target {
        TargetMonitor::All => true,
        TargetMonitor::Id(id) => id == &a.monitor_id,
        TargetMonitor::Primary => status
            .monitors
            .iter()
            .any(|m| m.is_primary && m.id == a.monitor_id),
    })
}

/// Supported local video extensions when adding files or scanning folders.
pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "webm", "mkv", "mov", "wmv", "m4v"];

/// Supported local web wallpaper extensions.
pub const WEB_EXTENSIONS: &[&str] = &["html", "htm"];

/// Visual category filter for the library grid and Quick Switcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibraryFilter {
    #[default]
    All,
    Favorites,
    Shaders,
    Videos,
    Images,
    Web,
}

/// One wallpaper entry stored in the user's local library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryItem {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub source: WallpaperSource,
    pub favorite: bool,
    pub builtin: bool,
    /// Accent RGB swatch displayed on the library card and Quick Switcher row.
    pub accent_rgb: [u8; 3],
    pub added_epoch_secs: u64,
    /// Optional local preview image path (e.g. `assets/preview.jpg` for downloaded video packages).
    #[serde(default)]
    pub preview_path: Option<String>,
}

impl LibraryItem {
    /// A video keeps its identity when the playback fit or mute setting changes.
    pub fn matches_source(&self, source: &WallpaperSource) -> bool {
        match (&self.source, source) {
            (WallpaperSource::Video { path, .. }, WallpaperSource::Video { path: active, .. })
            | (WallpaperSource::Image { path, .. }, WallpaperSource::Image { path: active, .. }) => {
                path == active
            }
            (WallpaperSource::Web { url, .. }, WallpaperSource::Web { url: active, .. }) => {
                url == active
            }
            _ => self.source == *source,
        }
    }

    pub fn is_video(&self) -> bool {
        matches!(self.source, WallpaperSource::Video { .. })
    }

    pub fn is_web(&self) -> bool {
        matches!(self.source, WallpaperSource::Web { .. })
    }

    pub fn is_image(&self) -> bool {
        matches!(self.source, WallpaperSource::Image { .. })
    }

    pub fn kind_badge(&self) -> &'static str {
        match self.source {
            WallpaperSource::Shader { .. } => "Shader",
            WallpaperSource::Video { .. } => "Video",
            WallpaperSource::Web { .. } => "Web",
            WallpaperSource::Image { .. } => "Image",
        }
    }

    /// Resolve a local image file to display as this card's visual thumbnail, if available.
    pub fn thumbnail_source_path(&self) -> Option<PathBuf> {
        if let Some(p) = &self.preview_path {
            let pb = PathBuf::from(p);
            if pb.exists() {
                return Some(pb);
            }
        }
        if let WallpaperSource::Image { path, .. } = &self.source {
            let pb = PathBuf::from(path);
            if pb.exists() {
                return Some(pb);
            }
        }
        None
    }
}

/// Persistent local wallpaper library (`%APPDATA%\vesper-engine\library.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalLibrary {
    pub items: Vec<LibraryItem>,
}

impl Default for LocalLibrary {
    fn default() -> Self {
        Self {
            items: default_builtin_items(),
        }
    }
}

impl LocalLibrary {
    pub fn store_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("vesper-engine").join("library.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::store_path() else {
            return Self::default();
        };
        if !path.exists() {
            return Self::default();
        }
        match fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<Self>(&raw) {
                Ok(mut lib) => {
                    lib.ensure_builtins();
                    debug!(path = %path.display(), count = lib.items.len(), "loaded local library");
                    lib
                }
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "failed to parse library.json; resetting to defaults");
                    Self::default()
                }
            },
            Err(err) => {
                warn!(path = %path.display(), error = %err, "failed to read library.json");
                Self::default()
            }
        }
    }

    /// Non-blocking async save via `tokio::fs` so `update()` never blocks on disk I/O.
    pub async fn save_async(self) {
        let Some(path) = Self::store_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        match serde_json::to_string_pretty(&self) {
            Ok(json) => {
                if let Err(err) = tokio::fs::write(&path, json).await {
                    warn!(path = %path.display(), error = %err, "failed to save library.json");
                }
            }
            Err(err) => warn!(error = %err, "failed to serialize library"),
        }
    }

    /// Ensure all built-in WGSL shader presets are present without overwriting favorite flags.
    pub fn ensure_builtins(&mut self) {
        for builtin in default_builtin_items() {
            if !self.items.iter().any(|i| i.id == builtin.id) {
                self.items.insert(0, builtin);
            }
        }
    }

    /// Add a local video file if it does not already exist in the library.
    ///
    /// Returns `Some(item)` if added, or `None` if already present or unsupported.
    pub fn add_video_file(&mut self, path: &Path, fit: VideoFit) -> Option<LibraryItem> {
        if !is_supported_video_path(path) {
            return None;
        }
        let normalized = normalize_path_string(path);
        let id = format!("video:{}", normalized.to_ascii_lowercase());
        if self.items.iter().any(|i| i.id == id) {
            return None;
        }

        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled Video")
            .replace(['_', '-'], " ");
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("video")
            .to_ascii_uppercase();

        let item = LibraryItem {
            id,
            title,
            subtitle: format!("{ext} | {}", normalized),
            source: WallpaperSource::Video {
                path: normalized,
                fit,
                muted: true,
            },
            favorite: false,
            builtin: false,
            accent_rgb: pick_video_accent(self.items.len()),
            added_epoch_secs: now_epoch_secs(),
            preview_path: None,
        };
        self.items.push(item.clone());
        Some(item)
    }

    /// Add a local HTML/WebGL wallpaper entry to the library.
    pub fn add_web_file(&mut self, path: &Path) -> Option<LibraryItem> {
        let normalized = normalize_path_string(path);
        let id = format!("web:{}", normalized.to_ascii_lowercase());
        if self.items.iter().any(|i| i.id == id) {
            return None;
        }
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Web Wallpaper")
            .replace(['_', '-'], " ");
        let item = LibraryItem {
            id,
            title,
            subtitle: format!("HTML/WebGL | {normalized}"),
            source: WallpaperSource::Web {
                url: normalized,
                muted: true,
            },
            favorite: false,
            builtin: false,
            accent_rgb: [72, 168, 255],
            added_epoch_secs: now_epoch_secs(),
            preview_path: None,
        };
        self.items.push(item.clone());
        Some(item)
    }

    /// Register a downloaded `project.json` wallpaper package into the local library.
    pub fn upsert_package(
        &mut self,
        pkg: &vesper_catalog::InstalledPackage,
        accent_rgb: [u8; 3],
    ) -> LibraryItem {
        let id = format!("pkg:{}", pkg.manifest.id);
        let preview_path = pkg
            .manifest
            .preview
            .as_ref()
            .map(|rel| normalize_path_string(&pkg.root_dir.join(rel)));
        let item = LibraryItem {
            id: id.clone(),
            title: pkg.manifest.title.clone(),
            subtitle: if pkg.manifest.author.is_empty() {
                pkg.manifest.description.clone()
            } else {
                format!("{} | {}", pkg.manifest.description, pkg.manifest.author)
            },
            source: pkg.source.clone(),
            favorite: false,
            builtin: false,
            accent_rgb,
            added_epoch_secs: now_epoch_secs(),
            preview_path,
        };
        if let Some(existing) = self.items.iter_mut().find(|i| i.id == id) {
            existing.source = item.source.clone();
            existing.title = item.title.clone();
            existing.subtitle = item.subtitle.clone();
            existing.preview_path = item.preview_path.clone();
            return existing.clone();
        }
        self.items.push(item.clone());
        item
    }

    /// Scan a directory (1 level deep) and import all supported video files.
    pub fn scan_folder(&mut self, dir: &Path, fit: VideoFit) -> usize {
        let Ok(entries) = fs::read_dir(dir) else {
            return 0;
        };
        let mut added = 0;
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|de| de.path()))
            .filter(|p| p.is_file() && is_supported_video_path(p))
            .collect();
        paths.sort();

        for path in paths {
            if self.add_video_file(&path, fit).is_some() {
                added += 1;
            }
        }
        added
    }

    /// Toggle favorite status for an item by ID. Returns the new favorite state.
    pub fn toggle_favorite(&mut self, id: &str) -> Option<bool> {
        let item = self.items.iter_mut().find(|i| i.id == id)?;
        item.favorite = !item.favorite;
        Some(item.favorite)
    }

    /// Remove a user-added (non-builtin) wallpaper from the library.
    pub fn remove_item(&mut self, id: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|i| i.builtin || i.id != id);
        self.items.len() != before
    }

    /// Filter items by tab/category and free-text query (favorites ordered first in Quick Switcher).
    pub fn filtered<'a>(
        &'a self,
        filter: LibraryFilter,
        query: &str,
        favorites_first: bool,
    ) -> Vec<&'a LibraryItem> {
        let q = query.trim().to_ascii_lowercase();
        let mut result: Vec<&'a LibraryItem> = self
            .items
            .iter()
            .filter(|item| match filter {
                LibraryFilter::All => true,
                LibraryFilter::Favorites => item.favorite,
                LibraryFilter::Shaders => !item.is_video() && !item.is_web() && !item.is_image(),
                LibraryFilter::Videos => item.is_video(),
                LibraryFilter::Images => item.is_image(),
                LibraryFilter::Web => item.is_web(),
            })
            .filter(|item| {
                if q.is_empty() {
                    return true;
                }
                contains_ascii_icase(&item.title, &q)
                    || contains_ascii_icase(&item.subtitle, &q)
                    || contains_ascii_icase(&item.id, &q)
            })
            .collect();

        if favorites_first {
            result.sort_by(|a, b| b.favorite.cmp(&a.favorite));
        }

        result
    }
}

/// Zero-allocation ASCII case-insensitive substring match (expects `needle_lower` already lowercase).
fn contains_ascii_icase(haystack: &str, needle_lower: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle_lower.as_bytes();
    if nb.is_empty() {
        return true;
    }
    if nb.len() > hb.len() {
        return false;
    }
    hb.windows(nb.len()).any(|win| {
        win.iter()
            .zip(nb.iter())
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
    })
}

pub fn is_supported_video_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    VIDEO_EXTENSIONS
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(ext))
}

fn normalize_path_string(path: &Path) -> String {
    match fs::canonicalize(path) {
        Ok(canon) => {
            let s = canon.to_string_lossy().to_string();
            s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
        }
        Err(_) => path.to_string_lossy().to_string(),
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn pick_video_accent(seed: usize) -> [u8; 3] {
    const PALETTE: &[[u8; 3]] = &[
        [72, 149, 239],
        [155, 93, 229],
        [0, 187, 249],
        [241, 91, 181],
        [46, 196, 182],
    ];
    PALETTE[seed % PALETTE.len()]
}

fn default_builtin_items() -> Vec<LibraryItem> {
    vec![
        LibraryItem {
            id: "shader:vesper-aurora".into(),
            title: "Vesper Aurora".into(),
            subtitle: "Slowly flowing emerald and violet northern lights over a twilight sky."
                .into(),
            source: WallpaperSource::Shader {
                id: "vesper-aurora".into(),
            },
            favorite: true,
            builtin: true,
            accent_rgb: [28, 214, 173],
            added_epoch_secs: 0,
            preview_path: None,
        },
        LibraryItem {
            id: "shader:vesper-waves".into(),
            title: "Silk Waves".into(),
            subtitle: "Harmonic glowing ribbons undulating smoothly across the desktop.".into(),
            source: WallpaperSource::Shader {
                id: "vesper-waves".into(),
            },
            favorite: false,
            builtin: true,
            accent_rgb: [99, 134, 255],
            added_epoch_secs: 0,
            preview_path: None,
        },
        LibraryItem {
            id: "shader:vesper-dusk".into(),
            title: "Vesper Dusk".into(),
            subtitle: "Warm twilight gradient with bass-pulsing sun and parallax hills.".into(),
            source: WallpaperSource::Shader {
                id: "vesper-dusk".into(),
            },
            favorite: false,
            builtin: true,
            accent_rgb: [240, 118, 76],
            added_epoch_secs: 0,
            preview_path: None,
        },
        LibraryItem {
            id: "shader:vesper-spectrum".into(),
            title: "Audio Spectrum".into(),
            subtitle: "Real-time 16-band WASAPI FFT neon visualizer with floor reflection.".into(),
            source: WallpaperSource::Shader {
                id: "vesper-spectrum".into(),
            },
            favorite: true,
            builtin: true,
            accent_rgb: [168, 98, 255],
            added_epoch_secs: 0,
            preview_path: None,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_library_seeds_builtin_shaders_and_protects_them() {
        let mut lib = LocalLibrary::default();
        assert_eq!(lib.items.len(), 4);
        assert!(!lib.remove_item("shader:vesper-aurora"));
        assert_eq!(lib.items.len(), 4);
    }

    #[test]
    fn add_video_deduplicates_toggles_favorite_and_filters() {
        let mut lib = LocalLibrary::default();
        let p = Path::new(r"C:\Videos\neon_rain.mp4");
        let added = lib.add_video_file(p, VideoFit::Cover).expect("add video");
        assert_eq!(added.title, "neon rain");
        assert!(lib.add_video_file(p, VideoFit::Cover).is_none());

        assert_eq!(lib.toggle_favorite(&added.id), Some(true));
        let favs = lib.filtered(LibraryFilter::Favorites, "", false);
        assert_eq!(favs.len(), 3); // vesper-aurora + vesper-spectrum + neon rain

        let search = lib.filtered(LibraryFilter::All, "neon rain", true);
        assert_eq!(search.len(), 1);
        assert_eq!(search[0].id, added.id);

        assert!(lib.remove_item(&added.id));
        assert_eq!(lib.items.len(), 4);
    }

    #[test]
    fn current_video_is_identified_independently_of_playback_options() {
        let mut library = LocalLibrary::default();
        let video = library
            .add_video_file(Path::new("rain.mp4"), VideoFit::Cover)
            .unwrap();
        let mut active = video.source.clone();
        if let WallpaperSource::Video { fit, muted, .. } = &mut active {
            *fit = VideoFit::Contain;
            *muted = !*muted;
        }
        assert!(video.matches_source(&active));
        assert!(!library.items[0].matches_source(&active));
    }

    #[test]
    fn json_roundtrip_preserves_library_state() {
        let mut lib = LocalLibrary::default();
        lib.add_video_file(Path::new(r"C:\Loops\cyber.webm"), VideoFit::Contain);
        let json = serde_json::to_string(&lib).unwrap();
        let parsed: LocalLibrary = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.items, lib.items);
    }
}
