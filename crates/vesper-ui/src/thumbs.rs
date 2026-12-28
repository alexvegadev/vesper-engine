use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use tracing::debug;
use vesper_catalog::CatalogClient;

/// Still frames rendered from vesper-render's built-in WGSL with sample audio.
/// Store the compressed bytes in the binary and let iced reuse each image handle.
pub fn builtin_thumbnails() -> std::collections::HashMap<String, iced::widget::image::Handle> {
    [
        (
            "shader:vesper-aurora",
            include_bytes!("../res/previews/aurora.jpg").as_slice(),
        ),
        (
            "shader:vesper-waves",
            include_bytes!("../res/previews/waves.jpg").as_slice(),
        ),
        (
            "shader:vesper-dusk",
            include_bytes!("../res/previews/dusk.jpg").as_slice(),
        ),
        (
            "shader:vesper-spectrum",
            include_bytes!("../res/previews/spectrum.jpg").as_slice(),
        ),
    ]
    .into_iter()
    .map(|(id, bytes)| {
        (
            id.to_owned(),
            iced::widget::image::Handle::from_bytes(bytes),
        )
    })
    .collect()
}

/// Target thumbnail dimensions for 16:9 gallery cards (440×248 ≈ 436 KB RGBA in memory,
/// ~18 KB as a cached resized JPEG on disk).
pub const THUMB_WIDTH: u32 = 440;
pub const THUMB_HEIGHT: u32 = 248;

/// Maximum on-disk thumbnail cache size (48 MiB) before pruning oldest entries.
const MAX_DISK_CACHE_BYTES: u64 = 48 * 1024 * 1024;
static WRITES_SINCE_PRUNE: AtomicUsize = AtomicUsize::new(0);

/// Decoded RGBA pixel buffer ready to turn into an `iced::widget::image::Handle`.
#[derive(Debug, Clone)]
pub struct DecodedThumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Directory for cached remote catalog thumbnails (`%LOCALAPPDATA%\vesper-engine\cache\thumbs`).
pub fn thumb_cache_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("vesper-engine").join("cache").join("thumbs"))
}

fn sanitize_cache_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len().min(80));
    for ch in key.chars().take(80) {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() { "thumb".into() } else { out }
}

/// Fetch a remote preview URL (with pre-resized JPEG disk cache) and decode to 16:9 RGBA on a
/// blocking worker thread so the UI thread stays at 60 FPS.
pub async fn fetch_remote_thumbnail(
    client: CatalogClient,
    cache_key: String,
    url: String,
) -> Option<DecodedThumb> {
    if !url.starts_with("https://") {
        return None;
    }

    let safe_key = sanitize_cache_key(&cache_key);
    let cache_dir = thumb_cache_dir();
    let resized_path = cache_dir
        .as_ref()
        .map(|dir| dir.join(format!("{safe_key}.jpg")));

    // 1. Try pre-resized JPEG disk cache first (~10-30x faster decode than full UHD originals).
    if let Some(ref path) = resized_path {
        if let Ok(bytes) = tokio::fs::read(path).await {
            if let Some(decoded) = decode_and_resize_async(bytes).await {
                return Some(decoded);
            }
        }
    }

    // 2. Fetch over HTTPS
    let bytes = match client.fetch_preview_bytes(&url).await {
        Ok(b) if !b.is_empty() => b,
        Ok(_) => return None,
        Err(err) => {
            debug!(url = %url, error = %err, "thumbnail fetch failed");
            return None;
        }
    };

    // 3. Decode, resize to 440×248, and persist the compact resized JPEG to disk on worker thread.
    let persist_path = resized_path;
    let prune_dir = cache_dir;
    tokio::task::spawn_blocking(move || {
        let decoded = decode_and_resize_rgba(&bytes, THUMB_WIDTH, THUMB_HEIGHT)?;
        if let Some(path) = persist_path {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Some(jpeg) = encode_resized_jpeg(&decoded) {
                let _ = std::fs::write(&path, jpeg);
                if WRITES_SINCE_PRUNE.fetch_add(1, Ordering::Relaxed) % 32 == 31 {
                    if let Some(dir) = prune_dir {
                        prune_disk_cache(&dir, MAX_DISK_CACHE_BYTES);
                    }
                }
            }
        }
        Some(decoded)
    })
    .await
    .ok()
    .flatten()
}

/// Load a local image file (or package `preview.jpg`) asynchronously and resize to 16:9 RGBA.
pub async fn load_local_thumbnail(path: PathBuf) -> Option<DecodedThumb> {
    let bytes = tokio::fs::read(&path).await.ok()?;
    decode_and_resize_async(bytes).await
}

async fn decode_and_resize_async(bytes: Vec<u8>) -> Option<DecodedThumb> {
    tokio::task::spawn_blocking(move || decode_and_resize_rgba(&bytes, THUMB_WIDTH, THUMB_HEIGHT))
        .await
        .ok()
        .flatten()
}

pub fn decode_and_resize_rgba(bytes: &[u8], target_w: u32, target_h: u32) -> Option<DecodedThumb> {
    let img = image::load_from_memory(bytes).ok()?;
    let rgba = if img.width() == target_w && img.height() == target_h {
        img.to_rgba8()
    } else {
        img.resize_to_fill(target_w, target_h, FilterType::Triangle)
            .to_rgba8()
    };
    Some(DecodedThumb {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

fn encode_resized_jpeg(thumb: &DecodedThumb) -> Option<Vec<u8>> {
    // Convert RGBA -> RGB for compact JPEG storage (~15-25 KB per 440×248 card).
    let mut rgb = Vec::with_capacity((thumb.width * thumb.height * 3) as usize);
    for px in thumb.rgba.chunks_exact(4) {
        rgb.extend_from_slice(&px[..3]);
    }
    let mut out = Vec::with_capacity(24 * 1024);
    let mut encoder = JpegEncoder::new_with_quality(&mut out, 82);
    encoder
        .encode(
            &rgb,
            thumb.width,
            thumb.height,
            image::ExtendedColorType::Rgb8,
        )
        .ok()?;
    Some(out)
}

fn prune_disk_cache(dir: &Path, max_bytes: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                let len = meta.len();
                let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                total = total.saturating_add(len);
                files.push((path, len, mtime));
            }
        }
    }
    if total <= max_bytes {
        return;
    }
    files.sort_by_key(|(_, _, mtime)| *mtime);
    for (path, len, _) in files {
        if total <= max_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_has_a_decodable_widescreen_preview() {
        let thumbnails = builtin_thumbnails();
        for item in crate::library::LocalLibrary::default().items {
            let Some(iced::widget::image::Handle::Bytes(_, bytes)) = thumbnails.get(&item.id)
            else {
                panic!("Missing preview for {}", item.id);
            };
            let preview = image::load_from_memory(bytes).expect("valid embedded preview");
            assert_eq!(preview.width() * 9, preview.height() * 16);
        }
    }

    #[test]
    fn decodes_and_resizes_png_to_exact_thumbnail_dimensions() {
        let mut img = image::RgbaImage::new(64, 32);
        for p in img.pixels_mut() {
            *p = image::Rgba([32, 224, 176, 255]);
        }
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        let decoded = decode_and_resize_rgba(&buf.into_inner(), 160, 90).expect("decode png");
        assert_eq!(decoded.width, 160);
        assert_eq!(decoded.height, 90);
        assert_eq!(decoded.rgba.len(), 160 * 90 * 4);
    }
}
