use vesper_protocol::PaletteInfo;

/// Reference dark Windows 11 surface (`#14161E`) for WCAG contrast checks.
pub const DARK_SURFACE_RGB: [u8; 3] = [20, 22, 30];

/// Reference light Windows 11 surface (`#F7F8FA`) for WCAG contrast checks.
pub const LIGHT_SURFACE_RGB: [u8; 3] = [247, 248, 250];

/// WCAG 2.1 AA minimum contrast ratio for normal text and UI controls.
pub const WCAG_AA_RATIO: f32 = 4.5;

/// Compute WCAG 2.1 relative luminance in `[0.0, 1.0]`.
pub fn relative_luminance(rgb: [u8; 3]) -> f32 {
    let r = linearize_channel(rgb[0]);
    let g = linearize_channel(rgb[1]);
    let b = linearize_channel(rgb[2]);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn linearize_channel(c: u8) -> f32 {
    let s = c as f32 / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Compute WCAG 2.1 contrast ratio in `[1.0, 21.0]`.
pub fn contrast_ratio(a: [u8; 3], b: [u8; 3]) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Ensure an extracted accent color achieves at least WCAG AA (4.5:1) contrast against
/// [`DARK_SURFACE_RGB`] by gently increasing HSL lightness while preserving hue.
pub fn ensure_wcag_aa_on_dark(rgb: [u8; 3]) -> [u8; 3] {
    if contrast_ratio(rgb, DARK_SURFACE_RGB) >= WCAG_AA_RATIO {
        return rgb;
    }

    let (h, s, mut l) = rgb_to_hsl(rgb);
    let clamped_s = s.clamp(0.35, 0.92);
    for _ in 0..24 {
        l = (l + 0.03).min(0.88);
        let candidate = hsl_to_rgb(h, clamped_s, l);
        if contrast_ratio(candidate, DARK_SURFACE_RGB) >= WCAG_AA_RATIO {
            return candidate;
        }
    }
    hsl_to_rgb(h, clamped_s, 0.80)
}

/// Build a complete [`PaletteInfo`] snapshot with WCAG contrast ratios and hex code.
pub fn build_palette_info(raw_rgb: [u8; 3], synced_to_dwm: bool) -> PaletteInfo {
    let accent = ensure_wcag_aa_on_dark(raw_rgb);
    let contrast_dark = contrast_ratio(accent, DARK_SURFACE_RGB);
    let contrast_light = contrast_ratio(accent, LIGHT_SURFACE_RGB);

    PaletteInfo {
        accent_rgb: accent,
        accent_hex: format!("#{:02X}{:02X}{:02X}", accent[0], accent[1], accent[2]),
        contrast_on_dark: (contrast_dark * 10.0).round() / 10.0,
        contrast_on_light: (contrast_light * 10.0).round() / 10.0,
        wcag_aa_dark: contrast_dark >= WCAG_AA_RATIO,
        wcag_aa_light: contrast_light >= WCAG_AA_RATIO,
        synced_to_dwm,
    }
}

/// Signature vibrant accent color for each built-in WGSL shader.
pub fn palette_for_shader(shader_id: &str) -> [u8; 3] {
    match shader_id {
        "vesper-aurora" => [28, 214, 173],
        "vesper-waves" => [102, 138, 255],
        "vesper-dusk" => [242, 122, 82],
        "vesper-spectrum" => [168, 98, 255],
        _ => [28, 214, 173],
    }
}

/// Extract a vibrant dominant accent color from a BGRA8 video/image frame using
/// chroma-weighted 4-bit-per-channel color quantization.
pub fn extract_dominant_accent_bgra(pixels: &[u8], width: u32, height: u32) -> [u8; 3] {
    let pixel_count = (width as usize).saturating_mul(height as usize);
    if pixel_count == 0 || pixels.len() < pixel_count * 4 {
        return [28, 214, 173];
    }

    // 16×16×16 = 4096 RGB quantization bins
    let mut scores = vec![0.0_f32; 4096];
    let mut sum_r = vec![0.0_f32; 4096];
    let mut sum_g = vec![0.0_f32; 4096];
    let mut sum_b = vec![0.0_f32; 4096];
    let mut counts = vec![0.0_f32; 4096];

    // Subsample evenly (~2048 pixels max) for sub-millisecond extraction.
    let stride = (pixel_count / 2048).max(1);
    let mut idx = 0usize;
    while idx < pixel_count {
        let base = idx * 4;
        let b = pixels[base];
        let g = pixels[base + 1];
        let r = pixels[base + 2];

        let max_c = r.max(g).max(b) as f32 / 255.0;
        let min_c = r.min(g).min(b) as f32 / 255.0;
        let chroma = max_c - min_c;
        let lum = (max_c + min_c) * 0.5;

        // Favor rich chromatic accents over muddy shadows or blown-out whites.
        let weight = if lum < 0.08 || lum > 0.94 {
            0.05
        } else {
            0.2 + chroma * chroma * 4.0
        };

        let bin = (((r >> 4) as usize) << 8) | (((g >> 4) as usize) << 4) | ((b >> 4) as usize);
        scores[bin] += weight;
        sum_r[bin] += r as f32;
        sum_g[bin] += g as f32;
        sum_b[bin] += b as f32;
        counts[bin] += 1.0;

        idx += stride;
    }

    let best_bin = scores
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(i, _)| i)
        .unwrap_or(0);

    if counts[best_bin] <= 0.0 {
        return [28, 214, 173];
    }

    [
        (sum_r[best_bin] / counts[best_bin]).round().clamp(0.0, 255.0) as u8,
        (sum_g[best_bin] / counts[best_bin]).round().clamp(0.0, 255.0) as u8,
        (sum_b[best_bin] / counts[best_bin]).round().clamp(0.0, 255.0) as u8,
    ]
}

fn rgb_to_hsl(rgb: [u8; 3]) -> (f32, f32, f32) {
    let r = rgb[0] as f32 / 255.0;
    let g = rgb[1] as f32 / 255.0;
    let b = rgb[2] as f32 / 255.0;

    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;

    if (max - min).abs() < 1e-6 {
        return (0.0, 0.0, l);
    }

    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };

    let mut h = if (max - r).abs() < 1e-6 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < 1e-6 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    (h, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [u8; 3] {
    if s <= 1e-6 {
        let v = (l * 255.0).round().clamp(0.0, 255.0) as u8;
        return [v, v, v];
    }

    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;

    let r = hue_to_rgb(p, q, h + 1.0 / 3.0);
    let g = hue_to_rgb(p, q, h);
    let b = hue_to_rgb(p, q, h - 1.0 / 3.0);

    [
        (r * 255.0).round().clamp(0.0, 255.0) as u8,
        (g * 255.0).round().clamp(0.0, 255.0) as u8,
        (b * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

fn hue_to_rgb(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 0.5 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wcag_contrast_matches_known_black_white_ratio() {
        let ratio = contrast_ratio([0, 0, 0], [255, 255, 255]);
        assert!((ratio - 21.0).abs() < 0.05);
    }

    #[test]
    fn lifts_dark_accent_to_meet_wcag_aa_on_dark_surface() {
        let very_dark_blue = [18, 28, 70];
        assert!(contrast_ratio(very_dark_blue, DARK_SURFACE_RGB) < WCAG_AA_RATIO);

        let adjusted = ensure_wcag_aa_on_dark(very_dark_blue);
        assert!(contrast_ratio(adjusted, DARK_SURFACE_RGB) >= WCAG_AA_RATIO);
        // Should remain predominantly blue
        assert!(adjusted[2] > adjusted[0]);
    }

    #[test]
    fn extracts_dominant_vibrant_accent_from_bgra_buffer() {
        // 32x32 frame: 70% dark slate background, 30% bright vibrant coral/orange
        let mut pixels = Vec::with_capacity(32 * 32 * 4);
        for i in 0..(32 * 32) {
            if i % 3 == 0 {
                // BGRA for bright coral RGB(240, 96, 64)
                pixels.extend_from_slice(&[64, 96, 240, 255]);
            } else {
                // Dark neutral background RGB(15, 16, 20)
                pixels.extend_from_slice(&[20, 16, 15, 255]);
            }
        }
        let accent = extract_dominant_accent_bgra(&pixels, 32, 32);
        assert!(accent[0] > 200, "expected vibrant red/coral channel: {accent:?}");
        assert!(accent[0] > accent[2]);
    }
}
