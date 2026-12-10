use std::collections::HashSet;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncWriteExt, BufWriter};
use tracing::{info, warn};
use vesper_protocol::VideoFit;

use crate::CatalogError;
use crate::package::{
    InstalledPackage, PACKAGE_SCHEMA_VERSION, PROJECT_MANIFEST_FILE, PackageKind,
    VesperPackageManifest, load_package_dir, sanitize_id,
};

/// Maximum downloaded image size (30 MiB).
pub const MAX_IMAGE_DOWNLOAD_BYTES: u64 = 30 * 1024 * 1024;

/// Maximum downloaded video size (150 MiB).
pub const MAX_VIDEO_DOWNLOAD_BYTES: u64 = 150 * 1024 * 1024;

/// Maximum thumbnail preview image size (12 MiB).
pub const MAX_PREVIEW_BYTES: usize = 12 * 1024 * 1024;

const DENVERCODER1_IMAGES_URL: &str =
    "https://raw.githubusercontent.com/DenverCoder1/minimalistic-wallpaper-collection/main/api/generated/images.json";

/// In-memory TTL for the static DenverCoder1 collection index so paging/filtering doesn't
/// re-download and re-parse the full GitHub JSON on every navigation.
const DENVERCODER1_CACHE_TTL: Duration = Duration::from_secs(15 * 60);

/// Supported online wallpaper catalog providers (matching Aura's built-in sources).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogProvider {
    MotionBgs,
    LiveWallpapers4Free,
    Wallhaven,
    BingDaily,
    DenverCoder1,
    OpenFeed,
}

impl CatalogProvider {
    pub fn prefix(self) -> &'static str {
        match self {
            Self::MotionBgs => "motionbgs",
            Self::LiveWallpapers4Free => "lw4f",
            Self::Wallhaven => "wallhaven",
            Self::BingDaily => "bing",
            Self::DenverCoder1 => "denvercoder1",
            Self::OpenFeed => "catalog",
        }
    }

    pub fn is_live_video(self) -> bool {
        matches!(self, Self::MotionBgs | Self::LiveWallpapers4Free)
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::MotionBgs => "MotionBGS",
            Self::LiveWallpapers4Free => "LiveWP4Free",
            Self::Wallhaven => "Wallhaven",
            Self::BingDaily => "Bing Daily",
            Self::DenverCoder1 => "DenverCoder1",
            Self::OpenFeed => "Open Feed",
        }
    }
}

impl fmt::Display for CatalogProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MotionBgs => f.write_str("MotionBGS"),
            Self::LiveWallpapers4Free => f.write_str("LiveWallpapers4Free"),
            Self::Wallhaven => f.write_str("Wallhaven"),
            Self::BingDaily => f.write_str("Bing Daily"),
            Self::DenverCoder1 => f.write_str("DenverCoder1"),
            Self::OpenFeed => f.write_str("Open Catalog"),
        }
    }
}

/// Normalized wallpaper item returned by any online catalog provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub provider: CatalogProvider,
    pub id: String,
    pub title: String,
    pub author: String,
    pub resolution: String,
    pub kind: PackageKind,
    pub download_url: String,
    pub preview_url: String,
    pub source_url: String,
    pub license: String,
    pub accent_rgb: [u8; 3],
    pub tags: Vec<String>,
}

/// Async HTTP client for all Aura-inspired wallpaper catalogs (MotionBGS,
/// LiveWallpapers4Free, Wallhaven, Bing Daily, DenverCoder1, and open JSON feeds).
#[derive(Clone)]
pub struct CatalogClient {
    http: reqwest::Client,
    denvercoder1_cache: Arc<RwLock<Option<(Instant, Vec<DenverCoderItem>)>>>,
}

impl CatalogClient {
    pub fn new() -> Result<Self, CatalogError> {
        let http = reqwest::Client::builder()
            .user_agent(concat!(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) VesperEngine/",
                env!("CARGO_PKG_VERSION")
            ))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self {
            http,
            denvercoder1_cache: Arc::new(RwLock::new(None)),
        })
    }

    /// Fetch animated 4K/HD MP4 live wallpapers from MotionBGS (`motionbgs.com`).
    pub async fn fetch_motionbgs(
        &self,
        query: &str,
        page: u32,
    ) -> Result<Vec<CatalogEntry>, CatalogError> {
        let page = page.max(1);
        let q = query.trim();
        let req = if q.is_empty() {
            let url = if page == 1 {
                "https://motionbgs.com/".to_string()
            } else {
                format!("https://motionbgs.com/page/{page}/")
            };
            self.http.get(url)
        } else {
            self.http
                .get("https://motionbgs.com/search")
                .query(&[("q", q), ("page", &page.to_string())])
        };

        let html = req.send().await?.error_for_status()?.text().await?;
        Ok(parse_motionbgs_html(&html))
    }

    /// Fetch animated live MP4 wallpapers from LiveWallpapers4Free via its WordPress JSON API.
    pub async fn fetch_livewallpapers4free(
        &self,
        query: &str,
        page: u32,
        per_page: usize,
    ) -> Result<Vec<CatalogEntry>, CatalogError> {
        let page = page.max(1);
        let per_page = per_page.clamp(1, 30);
        let mut params = vec![
            ("per_page".to_string(), per_page.to_string()),
            ("page".to_string(), page.to_string()),
            ("_embed".to_string(), "1".to_string()),
        ];
        if !query.trim().is_empty() {
            params.push(("search".to_string(), query.trim().to_string()));
        }

        let resp = self
            .http
            .get("https://livewallpapers4free.com/wp-json/wp/v2/posts")
            .query(&params)
            .send()
            .await?;

        // WordPress returns 400 when `page` exceeds total pages.
        if resp.status() == reqwest::StatusCode::BAD_REQUEST {
            return Ok(Vec::new());
        }

        let posts: Vec<WpPost> = resp.error_for_status()?.json().await?;
        Ok(parse_livewallpapers4free_posts(posts))
    }

    /// Fetch the latest `count` (1–8) Bing Daily high-resolution wallpapers.
    pub async fn fetch_bing_daily(&self, count: usize) -> Result<Vec<CatalogEntry>, CatalogError> {
        let n = count.clamp(1, 8);
        let url = format!(
            "https://www.bing.com/HPImageArchive.aspx?format=js&idx=0&n={n}&mkt=en-US"
        );
        let resp: BingResponse = self
            .http
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(parse_bing_response(resp))
    }

    /// Search Wallhaven's public SFW catalog (`purity=100`).
    pub async fn search_wallhaven(
        &self,
        query: &str,
        api_key: Option<&str>,
        page: u32,
    ) -> Result<Vec<CatalogEntry>, CatalogError> {
        let mut params = vec![
            ("purity".to_string(), "100".to_string()),
            ("categories".to_string(), "111".to_string()),
            ("atleast".to_string(), "1920x1080".to_string()),
            ("page".to_string(), page.max(1).to_string()),
        ];
        if query.trim().is_empty() {
            params.push(("sorting".to_string(), "toplist".to_string()));
            params.push(("topRange".to_string(), "1M".to_string()));
        } else {
            params.push(("q".to_string(), query.trim().to_string()));
            params.push(("sorting".to_string(), "relevance".to_string()));
        }
        if let Some(key) = api_key.filter(|k| !k.trim().is_empty()) {
            params.push(("apikey".to_string(), key.trim().to_string()));
        }

        let resp: WallhavenResponse = self
            .http
            .get("https://wallhaven.cc/api/v1/search")
            .query(&params)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        Ok(parse_wallhaven_response(resp))
    }

    /// Fetch curated minimalist wallpapers from `DenverCoder1/minimalistic-wallpaper-collection`
    /// using a 15-minute in-memory TTL cache to avoid re-fetching the full index on page/search changes.
    pub async fn fetch_denvercoder1(
        &self,
        query: &str,
        page: u32,
        per_page: usize,
    ) -> Result<Vec<CatalogEntry>, CatalogError> {
        if let Ok(guard) = self.denvercoder1_cache.read() {
            if let Some((fetched_at, items)) = guard.as_ref() {
                if fetched_at.elapsed() < DENVERCODER1_CACHE_TTL {
                    return Ok(parse_denvercoder1_items(items, query, page, per_page));
                }
            }
        }

        let items: Vec<DenverCoderItem> = self
            .http
            .get(DENVERCODER1_IMAGES_URL)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let entries = parse_denvercoder1_items(&items, query, page, per_page);
        if let Ok(mut guard) = self.denvercoder1_cache.write() {
            *guard = Some((Instant::now(), items));
        }
        Ok(entries)
    }

    /// Query all 5 Aura wallpaper sources in parallel and interleave their results.
    /// Individual source failures are logged and skipped so partial outages never break browsing.
    pub async fn fetch_all_aura_sources(
        &self,
        query: &str,
        page: u32,
    ) -> Result<Vec<CatalogEntry>, CatalogError> {
        let page = page.max(1);
        let q = query.trim();

        let (mb, lw, wh, bing, dc) = tokio::join!(
            self.fetch_motionbgs(q, page),
            self.fetch_livewallpapers4free(q, page, 12),
            self.search_wallhaven(q, None, page),
            async {
                if page == 1 {
                    let res = self.fetch_bing_daily(8).await;
                    if q.is_empty() {
                        res
                    } else {
                        let q_low = q.to_ascii_lowercase();
                        res.map(|items| {
                            items
                                .into_iter()
                                .filter(|e| {
                                    e.title.to_ascii_lowercase().contains(&q_low)
                                        || e.author.to_ascii_lowercase().contains(&q_low)
                                })
                                .collect()
                        })
                    }
                } else {
                    Ok(Vec::new())
                }
            },
            self.fetch_denvercoder1(q, page, 12),
        );

        let mut buckets: Vec<Vec<CatalogEntry>> = Vec::new();
        let mut errors: Vec<String> = Vec::new();

        for (name, res) in [
            ("MotionBGS", mb),
            ("LiveWallpapers4Free", lw),
            ("Wallhaven", wh),
            ("Bing Daily", bing),
            ("DenverCoder1", dc),
        ] {
            match res {
                Ok(mut list) => {
                    list.truncate(12);
                    if !list.is_empty() {
                        buckets.push(list);
                    }
                }
                Err(err) => {
                    warn!(source = name, error = %err, "catalog source returned error");
                    errors.push(format!("{name}: {err}"));
                }
            }
        }

        if buckets.is_empty() && !errors.is_empty() {
            return Err(CatalogError::DownloadRejected(errors.join(" | ")));
        }

        // Round-robin interleave so every source surfaces right at the top of "All Sources".
        let max_len = buckets.iter().map(Vec::len).max().unwrap_or(0);
        let mut merged = Vec::with_capacity(buckets.iter().map(Vec::len).sum());
        for i in 0..max_len {
            for bucket in &buckets {
                if let Some(item) = bucket.get(i) {
                    merged.push(item.clone());
                }
            }
        }
        Ok(merged)
    }

    /// Fetch an open JSON catalog feed (for community live-wallpaper mirrors).
    pub async fn fetch_open_feed(&self, feed_url: &str) -> Result<Vec<CatalogEntry>, CatalogError> {
        if !feed_url.starts_with("https://") {
            return Err(CatalogError::DownloadRejected(
                "open catalog feed URL must use https://".into(),
            ));
        }
        let feed: OpenCatalogFeed = self
            .http
            .get(feed_url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(feed.items)
    }

    /// Download thumbnail preview image bytes over HTTPS (capped at `MAX_PREVIEW_BYTES`).
    pub async fn fetch_preview_bytes(&self, url: &str) -> Result<Vec<u8>, CatalogError> {
        if !url.starts_with("https://") {
            return Err(CatalogError::DownloadRejected(
                "refusing non-HTTPS preview URL".into(),
            ));
        }

        let mut resp = self
            .http
            .get(url)
            .timeout(Duration::from_secs(18))
            .send()
            .await?
            .error_for_status()?;

        if let Some(cl) = resp.content_length() {
            if cl > MAX_PREVIEW_BYTES as u64 {
                return Err(CatalogError::DownloadRejected(format!(
                    "preview image ({cl} bytes) exceeds limit"
                )));
            }
        }

        let mut buf = Vec::new();
        while let Some(chunk) = resp.chunk().await? {
            if buf.len().saturating_add(chunk.len()) > MAX_PREVIEW_BYTES {
                return Err(CatalogError::DownloadRejected(
                    "preview download exceeded size limit".into(),
                ));
            }
            buf.extend_from_slice(&chunk);
        }
        Ok(buf)
    }

    /// Download a catalog entry safely into `<packages_root>/<provider>-<id>/`, verify size &
    /// content type, compute its SHA-256 digest, optionally save a local thumbnail preview for
    /// video wallpapers, and write a complete `project.json` manifest.
    pub async fn download_to_package(
        &self,
        entry: &CatalogEntry,
        packages_root: &Path,
    ) -> Result<InstalledPackage, CatalogError> {
        if !entry.download_url.starts_with("https://") {
            return Err(CatalogError::DownloadRejected(
                "refusing non-HTTPS download URL".into(),
            ));
        }

        let max_bytes = match entry.kind {
            PackageKind::Video => MAX_VIDEO_DOWNLOAD_BYTES,
            _ => MAX_IMAGE_DOWNLOAD_BYTES,
        };

        let mut resp = self
            .http
            .get(&entry.download_url)
            .send()
            .await?
            .error_for_status()?;

        if let Some(cl) = resp.content_length() {
            if cl > max_bytes {
                return Err(CatalogError::DownloadRejected(format!(
                    "remote asset ({cl} bytes) exceeds limit ({max_bytes} bytes)"
                )));
            }
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        let ext = infer_safe_extension(&entry.download_url, &content_type, entry.kind)?;
        let pkg_id = sanitize_id(&format!("{}-{}", entry.provider.prefix(), entry.id));

        let pkg_dir = packages_root.join(&pkg_id);
        let assets_dir = pkg_dir.join("assets");
        tokio::fs::create_dir_all(&assets_dir).await?;

        let asset_filename = format!("wallpaper.{ext}");
        let final_asset = assets_dir.join(&asset_filename);
        let part_asset = assets_dir.join(format!("wallpaper.{ext}.part"));

        let file = tokio::fs::File::create(&part_asset).await?;
        let mut writer = BufWriter::with_capacity(64 * 1024, file);
        let mut hasher = Sha256::new();
        let mut downloaded = 0u64;

        while let Some(chunk) = resp.chunk().await? {
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > max_bytes {
                drop(writer);
                let _ = tokio::fs::remove_file(&part_asset).await;
                return Err(CatalogError::DownloadRejected(format!(
                    "download exceeded maximum allowed size ({max_bytes} bytes)"
                )));
            }
            hasher.update(&chunk);
            writer.write_all(&chunk).await?;
        }
        writer.flush().await?;
        drop(writer);

        if tokio::fs::try_exists(&final_asset).await.unwrap_or(false) {
            let _ = tokio::fs::remove_file(&final_asset).await;
        }
        tokio::fs::rename(&part_asset, &final_asset).await?;

        // For downloaded video wallpapers, save a local preview thumbnail so Library cards
        // display the real poster frame immediately without re-downloading.
        let mut preview_rel = None;
        if entry.kind == PackageKind::Video && entry.preview_url.starts_with("https://") {
            if let Ok(thumb_bytes) = self.fetch_preview_bytes(&entry.preview_url).await {
                if !thumb_bytes.is_empty() {
                    let preview_path = assets_dir.join("preview.jpg");
                    if tokio::fs::write(&preview_path, &thumb_bytes).await.is_ok() {
                        preview_rel = Some("assets/preview.jpg".to_string());
                    }
                }
            }
        }

        let sha256_hex = hex::encode(hasher.finalize());
        let manifest = VesperPackageManifest {
            schema_version: PACKAGE_SCHEMA_VERSION,
            id: pkg_id,
            title: entry.title.clone(),
            author: entry.author.clone(),
            description: format!("{} - {}", entry.provider, entry.resolution),
            kind: entry.kind,
            entry: format!("assets/{asset_filename}"),
            preview: preview_rel,
            fit: VideoFit::Cover,
            muted: true,
            tags: entry.tags.clone(),
            license: Some(entry.license.clone()),
            source_url: Some(entry.source_url.clone()),
            accent_hex: Some(format!(
                "#{:02X}{:02X}{:02X}",
                entry.accent_rgb[0], entry.accent_rgb[1], entry.accent_rgb[2]
            )),
            sha256: Some(sha256_hex),
        };

        tokio::fs::write(
            pkg_dir.join(PROJECT_MANIFEST_FILE),
            serde_json::to_string_pretty(&manifest)?,
        )
        .await?;

        info!(
            id = %manifest.id,
            bytes = downloaded,
            provider = %entry.provider,
            "downloaded catalog wallpaper package"
        );

        load_package_dir(&pkg_dir)
    }
}

fn infer_safe_extension(
    url: &str,
    content_type: &str,
    kind: PackageKind,
) -> Result<&'static str, CatalogError> {
    if content_type.contains("image/png") {
        return Ok("png");
    }
    if content_type.contains("image/webp") {
        return Ok("webp");
    }
    if content_type.contains("image/jpeg") || content_type.contains("image/jpg") {
        return Ok("jpg");
    }
    if content_type.contains("video/mp4") {
        return Ok("mp4");
    }
    if content_type.contains("video/webm") {
        return Ok("webm");
    }

    let lower_url = url.to_ascii_lowercase();
    for ext in ["png", "jpg", "jpeg", "webp", "mp4", "webm"] {
        if lower_url.contains(&format!(".{ext}")) {
            return Ok(if ext == "jpeg" { "jpg" } else { ext });
        }
    }

    match kind {
        PackageKind::Image => Ok("jpg"),
        PackageKind::Video => Ok("mp4"),
        PackageKind::Web => Ok("html"),
        PackageKind::Shader => Err(CatalogError::DownloadRejected(
            "shader presets cannot be downloaded as raw media".into(),
        )),
    }
}

// ---------------------------------------------------------------------------
// MotionBGS HTML parser
// ---------------------------------------------------------------------------

fn parse_motionbgs_html(html: &str) -> Vec<CatalogEntry> {
    let mut entries = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut cursor = html;

    while let Some(start_idx) = cursor.find("<a ") {
        let rest = &cursor[start_idx..];
        let Some(end_idx) = rest.find("</a>") else {
            break;
        };
        let block = &rest[..end_idx + 4];
        cursor = &rest[end_idx + 4..];

        // Look for cards pointing to `/media/<id>/<filename>.jpg`
        let Some(media_pos) = block.find("/media/") else {
            continue;
        };
        let after_media = &block[media_pos + 7..];
        let Some(slash_pos) = after_media.find('/') else {
            continue;
        };
        let id_str = &after_media[..slash_pos];
        if id_str.is_empty() || !id_str.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if !seen_ids.insert(id_str.to_string()) {
            continue;
        }

        // Extract the image filename (prefer `.jpg` so decoders always succeed cleanly)
        let after_id = &after_media[slash_pos + 1..];
        let file_end = after_id
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '>')
            .unwrap_or(after_id.len());
        let raw_file = &after_id[..file_end];
        let jpg_file = raw_file.strip_suffix(".webp").unwrap_or(raw_file);
        if jpg_file.is_empty() {
            continue;
        }

        // Extract href slug
        let slug = extract_attr_value(block, "href")
            .unwrap_or_default()
            .trim_start_matches('/')
            .to_string();

        // Extract title from `<span class=ttl>...</span>` or `title="..."`
        let title = extract_tag_text(block, "class=ttl")
            .or_else(|| extract_tag_text(block, "class=\"ttl\""))
            .or_else(|| {
                extract_attr_value(block, "title").map(|t| {
                    t.strip_suffix(" live wallpaper")
                        .unwrap_or(&t)
                        .to_string()
                })
            })
            .map(|t| decode_html_entities(t.trim()))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| format!("MotionBGS #{id_str}"));

        let quality_tag = extract_tag_text(block, "class=frm")
            .or_else(|| extract_tag_text(block, "class=\"frm\""))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "HD".into());

        let preview_url = format!("https://motionbgs.com/i/c/546x308/media/{id_str}/{jpg_file}");
        let download_url = format!("https://motionbgs.com/dl/hd/{id_str}/");
        let source_url = if slug.is_empty() {
            "https://motionbgs.com/".to_string()
        } else {
            format!("https://motionbgs.com/{slug}")
        };

        entries.push(CatalogEntry {
            provider: CatalogProvider::MotionBgs,
            id: id_str.to_string(),
            title,
            author: "MotionBGS Live".into(),
            resolution: format!("{quality_tag} Live MP4"),
            kind: PackageKind::Video,
            download_url,
            preview_url,
            source_url,
            license: "MotionBGS Free Live Wallpaper".into(),
            accent_rgb: [139, 92, 246],
            tags: vec!["motionbgs".into(), "live".into(), "video".into()],
        });
    }

    entries
}

fn extract_attr_value(tag_html: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=");
    let pos = tag_html.find(&needle)?;
    let rest = &tag_html[pos + needle.len()..];
    if let Some(stripped) = rest.strip_prefix('"') {
        let end = stripped.find('"')?;
        Some(stripped[..end].to_string())
    } else if let Some(stripped) = rest.strip_prefix('\'') {
        let end = stripped.find('\'')?;
        Some(stripped[..end].to_string())
    } else {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

fn extract_tag_text(html: &str, marker: &str) -> Option<String> {
    let pos = html.find(marker)?;
    let rest = &html[pos + marker.len()..];
    let gt = rest.find('>')?;
    let content = &rest[gt + 1..];
    let close = content.find('<')?;
    Some(content[..close].to_string())
}

// ---------------------------------------------------------------------------
// LiveWallpapers4Free WordPress JSON parser
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct WpPost {
    id: u64,
    link: String,
    title: WpRendered,
    content: WpRendered,
    #[serde(rename = "_embedded", default)]
    embedded: Option<WpEmbedded>,
}

#[derive(Debug, Deserialize)]
struct WpRendered {
    #[serde(default)]
    rendered: String,
}

#[derive(Debug, Deserialize)]
struct WpEmbedded {
    #[serde(rename = "wp:featuredmedia", default)]
    featured_media: Vec<WpMedia>,
}

#[derive(Debug, Deserialize)]
struct WpMedia {
    #[serde(default)]
    source_url: String,
    #[serde(default)]
    media_details: Option<WpMediaDetails>,
}

#[derive(Debug, Deserialize)]
struct WpMediaDetails {
    #[serde(default)]
    sizes: Option<WpMediaSizes>,
}

#[derive(Debug, Deserialize)]
struct WpMediaSizes {
    #[serde(default)]
    medium_large: Option<WpMediaSize>,
    #[serde(default)]
    medium: Option<WpMediaSize>,
}

#[derive(Debug, Deserialize)]
struct WpMediaSize {
    #[serde(default)]
    source_url: String,
}

fn parse_livewallpapers4free_posts(posts: Vec<WpPost>) -> Vec<CatalogEntry> {
    posts
        .into_iter()
        .filter_map(|post| {
            let mp4_url = extract_first_mp4_url(&post.content.rendered)?;
            let preview_url = post
                .embedded
                .as_ref()
                .and_then(|e| e.featured_media.first())
                .map(|m| {
                    m.media_details
                        .as_ref()
                        .and_then(|d| d.sizes.as_ref())
                        .and_then(|s| {
                            s.medium_large
                                .as_ref()
                                .or(s.medium.as_ref())
                                .map(|sz| sz.source_url.clone())
                        })
                        .filter(|u| !u.is_empty())
                        .unwrap_or_else(|| m.source_url.clone())
                })
                .unwrap_or_default();

            let title = decode_html_entities(post.title.rendered.trim());
            let title = if title.is_empty() {
                format!("Live Wallpaper #{}", post.id)
            } else {
                title
            };

            let resolution = if post.content.rendered.contains("3840")
                || post.content.rendered.to_ascii_lowercase().contains("4k")
            {
                "4K / HD Live MP4".into()
            } else {
                "HD Live MP4".into()
            };

            Some(CatalogEntry {
                provider: CatalogProvider::LiveWallpapers4Free,
                id: post.id.to_string(),
                title,
                author: "LiveWallpapers4Free".into(),
                resolution,
                kind: PackageKind::Video,
                download_url: mp4_url,
                preview_url,
                source_url: post.link,
                license: "LiveWallpapers4Free (Personal Use)".into(),
                accent_rgb: [236, 72, 153],
                tags: vec!["livewallpapers4free".into(), "live".into(), "video".into()],
            })
        })
        .collect()
}

fn extract_first_mp4_url(html: &str) -> Option<String> {
    let mut search = html;
    while let Some(idx) = search.find("https://") {
        let rest = &search[idx..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '\\'))
            .unwrap_or(rest.len());
        let candidate = &rest[..end];
        if candidate.to_ascii_lowercase().ends_with(".mp4") {
            return Some(candidate.to_string());
        }
        search = &rest[8..];
    }
    None
}

// ---------------------------------------------------------------------------
// Bing Daily JSON parser
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct BingResponse {
    images: Vec<BingImage>,
}

#[derive(Debug, Deserialize)]
struct BingImage {
    startdate: String,
    urlbase: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    copyright: String,
    #[serde(default)]
    copyrightlink: String,
}

fn parse_bing_response(resp: BingResponse) -> Vec<CatalogEntry> {
    resp.images
        .into_iter()
        .map(|img| {
            let download_url = format!("https://www.bing.com{}_UHD.jpg", img.urlbase);
            let preview_url = format!("https://www.bing.com{}_800x480.jpg", img.urlbase);
            let title = if img.title.trim().is_empty() {
                format!("Bing Daily {}", img.startdate)
            } else {
                img.title
            };
            CatalogEntry {
                provider: CatalogProvider::BingDaily,
                id: img.startdate,
                title,
                author: img.copyright.clone(),
                resolution: "3840x2160 UHD".into(),
                kind: PackageKind::Image,
                download_url,
                preview_url,
                source_url: img.copyrightlink,
                license: "Bing Daily Wallpaper (Personal Use)".into(),
                accent_rgb: [56, 178, 226],
                tags: vec!["bing".into(), "daily".into(), "uhd".into()],
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Wallhaven JSON parser
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct WallhavenResponse {
    data: Vec<WallhavenItem>,
}

#[derive(Debug, Deserialize)]
struct WallhavenItem {
    id: String,
    url: String,
    path: String,
    resolution: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    colors: Vec<String>,
    thumbs: WallhavenThumbs,
}

#[derive(Debug, Deserialize)]
struct WallhavenThumbs {
    #[serde(default)]
    small: String,
    #[serde(default)]
    large: String,
}

fn parse_wallhaven_response(resp: WallhavenResponse) -> Vec<CatalogEntry> {
    resp.data
        .into_iter()
        .map(|item| {
            let accent_rgb = item
                .colors
                .first()
                .and_then(|hex_str| parse_hex_rgb(hex_str))
                .unwrap_or([99, 134, 255]);
            let preview = if !item.thumbs.large.is_empty() {
                item.thumbs.large
            } else {
                item.thumbs.small
            };
            CatalogEntry {
                provider: CatalogProvider::Wallhaven,
                id: item.id.clone(),
                title: format!("Wallhaven #{}", item.id),
                author: format!("Wallhaven - {}", item.category),
                resolution: item.resolution,
                kind: PackageKind::Image,
                download_url: item.path,
                preview_url: preview,
                source_url: item.url,
                license: "Wallhaven (See Source Attribution)".into(),
                accent_rgb,
                tags: vec!["wallhaven".into(), item.category],
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// DenverCoder1 Minimalistic Wallpaper Collection parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct DenverCoderItem {
    name: String,
    download_url: String,
}

fn parse_denvercoder1_items(
    items: &[DenverCoderItem],
    query: &str,
    page: u32,
    per_page: usize,
) -> Vec<CatalogEntry> {
    let q = query.trim().to_ascii_lowercase();
    let per_page = per_page.clamp(1, 48);
    let skip = (page.saturating_sub(1) as usize) * per_page;

    items
        .iter()
        .filter(|it| {
            let low = it.name.to_ascii_lowercase();
            let supported = low.ends_with(".jpg")
                || low.ends_with(".jpeg")
                || low.ends_with(".png")
                || low.ends_with(".webp");
            supported && (q.is_empty() || low.contains(&q))
        })
        .skip(skip)
        .take(per_page)
        .map(|it| {
            let stem = it
                .name
                .rsplit_once('.')
                .map(|(s, _)| s)
                .unwrap_or(&it.name);
            let (author, raw_title) = match stem.split_once('-') {
                Some((a, t)) if !a.is_empty() && !t.is_empty() => (a, t),
                _ => ("DenverCoder1", stem),
            };
            let title = prettify_slug(raw_title);
            let author_pretty = prettify_slug(author);
            let id = sanitize_id(stem);
            CatalogEntry {
                provider: CatalogProvider::DenverCoder1,
                id,
                title,
                author: format!("by {author_pretty}"),
                resolution: "Minimalist HD+".into(),
                kind: PackageKind::Image,
                download_url: it.download_url.clone(),
                preview_url: it.download_url.clone(),
                source_url: format!(
                    "https://github.com/DenverCoder1/minimalistic-wallpaper-collection/blob/main/images/{}",
                    it.name
                ),
                license: "DenverCoder1 Minimalistic Collection".into(),
                accent_rgb: [245, 158, 11],
                tags: vec!["denvercoder1".into(), "minimalist".into()],
            }
        })
        .collect()
}

fn prettify_slug(raw: &str) -> String {
    raw.split(['_', '-'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn decode_html_entities(input: &str) -> String {
    input
        .replace("&#8211;", "-")
        .replace("&#8212;", "-")
        .replace("&#8216;", "'")
        .replace("&#8217;", "'")
        .replace("&#8220;", "\"")
        .replace("&#8221;", "\"")
        .replace("&#038;", "&")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

#[derive(Debug, Deserialize)]
struct OpenCatalogFeed {
    items: Vec<CatalogEntry>,
}

fn parse_hex_rgb(raw: &str) -> Option<[u8; 3]> {
    let s = raw.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some([r, g, b])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bing_daily_json_fixture() {
        let json = r#"{
            "images": [{
                "startdate": "20261205",
                "urlbase": "/th?id=OHR.AuroraTest_EN-US1234",
                "title": "Northern Lights Over Tromso",
                "copyright": "Photo by Test Photographer",
                "copyrightlink": "https://www.bing.com/search?q=aurora"
            }]
        }"#;
        let parsed: BingResponse = serde_json::from_str(json).unwrap();
        let entries = parse_bing_response(parsed);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "Northern Lights Over Tromso");
        assert!(entries[0].download_url.ends_with("_UHD.jpg"));
        assert!(entries[0].preview_url.ends_with("_800x480.jpg"));
    }

    #[test]
    fn parses_wallhaven_json_fixture_and_accent_color() {
        let json = r##"{
            "data": [{
                "id": "ab12cd",
                "url": "https://wallhaven.cc/w/ab12cd",
                "path": "https://w.wallhaven.cc/full/ab/wallhaven-ab12cd.jpg",
                "resolution": "3840x2160",
                "category": "general",
                "colors": ["#1CD6AD"],
                "thumbs": { "large": "https://th.wallhaven.cc/lg/ab/ab12cd.jpg", "small": "" }
            }]
        }"##;
        let parsed: WallhavenResponse = serde_json::from_str(json).unwrap();
        let entries = parse_wallhaven_response(parsed);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].accent_rgb, [0x1C, 0xD6, 0xAD]);
        assert_eq!(entries[0].resolution, "3840x2160");
    }

    #[test]
    fn parses_motionbgs_html_listing() {
        let html = r#"
            <div class=tmb>
              <a title="Yuji Itadori Crimson Strike live wallpaper" href=/yuji-itadori-crimson-strike>
                <figure><picture>
                  <img src=/i/c/364x205/media/9281/yuji-itadori-crimson-strike.3840x2160.jpg>
                </picture></figure>
                <span class=ttl>Yuji Itadori Crimson Strike</span>
                <span class=frm> 4K </span>
              </a>
            </div>
        "#;
        let entries = parse_motionbgs_html(html);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].provider, CatalogProvider::MotionBgs);
        assert_eq!(entries[0].id, "9281");
        assert_eq!(entries[0].title, "Yuji Itadori Crimson Strike");
        assert_eq!(entries[0].kind, PackageKind::Video);
        assert_eq!(entries[0].download_url, "https://motionbgs.com/dl/hd/9281/");
        assert!(entries[0].preview_url.contains("/media/9281/"));
    }

    #[test]
    fn parses_livewallpapers4free_wp_post() {
        let json = r#"[
            {
                "id": 54091,
                "link": "https://livewallpapers4free.com/yuta/",
                "title": { "rendered": "Yuta &#8211; Jujutsu Kaisen" },
                "content": { "rendered": "<video><source src=\"https://livewallpapers4free.com/wp-content/uploads/2026/11/yuta.mp4\"></video>" },
                "_embedded": {
                    "wp:featuredmedia": [{
                        "source_url": "https://livewallpapers4free.com/wp-content/uploads/2026/11/yuta_thumb.jpg"
                    }]
                }
            }
        ]"#;
        let posts: Vec<WpPost> = serde_json::from_str(json).unwrap();
        let entries = parse_livewallpapers4free_posts(posts);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].provider, CatalogProvider::LiveWallpapers4Free);
        assert_eq!(entries[0].title, "Yuta - Jujutsu Kaisen");
        assert_eq!(entries[0].kind, PackageKind::Video);
        assert!(entries[0].download_url.ends_with(".mp4"));
        assert!(entries[0].preview_url.ends_with("yuta_thumb.jpg"));
    }

    #[test]
    fn parses_denvercoder1_collection_and_filters() {
        let json = r#"[
            { "name": "aarngiri-digital_love_of_city.jpg", "download_url": "https://raw.githubusercontent.com/DenverCoder1/minimalistic-wallpaper-collection/main/images/aarngiri-digital_love_of_city.jpg" },
            { "name": "notes.txt", "download_url": "https://example.com/notes.txt" }
        ]"#;
        let items: Vec<DenverCoderItem> = serde_json::from_str(json).unwrap();
        let entries = parse_denvercoder1_items(&items, "city", 1, 20);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "Digital Love Of City");
        assert_eq!(entries[0].author, "by Aarngiri");
        assert_eq!(entries[0].kind, PackageKind::Image);
    }
}
