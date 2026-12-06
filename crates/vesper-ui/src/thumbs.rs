use std::path::PathBuf;

use image::imageops::FilterType;
use tracing::debug;
use vesper_catalog::CatalogClient;

/// Target thumbnail dimensions for 16:9 gallery cards (440×248 ≈ 436 KB RGBA).
pub const THUMB_WIDTH: u32 = 440;
pub const THUMB_HEIGHT: u32 = 248;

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
    if out.is_empty() {
        "thumb".into()
    } else {
        out
    }
}

/// Fetch a remote preview URL (with local disk cache) and decode/resize to 16:9 RGBA on a
/// blocking worker thread so the UI thread stays at 60 FPS.
pub async fn fetch_remote_thumbnail(
    client: CatalogClient,
    cache_key: String,
    url: String,
) -> Option<DecodedThumb> {
    if !url.starts_with("https://") {
        return None;
    }

    let cache_path = thumb_cache_dir().map(|dir| dir.join(format!("{}.img", sanitize_cache_key(&cache_key))));

    // 1. Try disk cache first
    if let Some(ref path) = cache_path {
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

    // 3. Persist raw compressed bytes to local disk cache (best-effort)
    if let Some(path) = cache_path {
        if let Some(parent) = path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        let _ = tokio::fs::write(&path, &bytes).await;
    }

    decode_and_resize_async(bytes).await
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
    let resized = img.resize_to_fill(target_w, target_h, FilterType::Triangle);
    let rgba = resized.to_rgba8();
    Some(DecodedThumb {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
