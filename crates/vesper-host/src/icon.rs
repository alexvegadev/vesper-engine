//! Procedural twilight-aurora Vesper emblem shared across the system tray,
//! `iced` window/taskbar icon, frameless titlebar badge, and embedded Windows `.ico`.

/// Generate a crisp square RGBA twilight-aurora Vesper emblem at any target resolution.
///
/// At `size == 32`, this produces the exact 32x32 notification-area tray icon bitmap.
/// Larger sizes scale the same vector math with 1px edge anti-aliasing for sharp
/// HiDPI taskbar, Alt+Tab, titlebar, and executable icons.
pub fn generate_vesper_icon_rgba(size: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (size as usize) * (size as usize) * 4];
    if size == 0 {
        return rgba;
    }

    let center = (size as f32 - 1.0) * 0.5;
    let scale = size as f32 / 32.0;
    let outer_r = 14.5_f32;

    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 - center) / scale;
            let dy = (y as f32 - center) / scale;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = ((y * size + x) * 4) as usize;

            if dist <= outer_r {
                let edge_aa = ((outer_r - dist) * scale).clamp(0.0, 1.0);
                let t = (x as f32 + y as f32) / ((size * 2) as f32);

                let mut r = 24.0 + t * 54.0;
                let mut g = 22.0 + (1.0 - t) * 45.0;
                let mut b = 68.0 + t * 110.0;

                let v_dist = ((dx.abs() * 1.15 - (dy + 4.5)).abs()).min(99.0);
                if dy > -7.0 && dy < 9.0 && v_dist < 2.6 {
                    let glow = 1.0 - (v_dist / 2.6);
                    r = r * (1.0 - glow) + 38.0 * glow;
                    g = g * (1.0 - glow) + 235.0 * glow;
                    b = b * (1.0 - glow) + 195.0 * glow;
                }

                rgba[idx] = r.clamp(0.0, 255.0) as u8;
                rgba[idx + 1] = g.clamp(0.0, 255.0) as u8;
                rgba[idx + 2] = b.clamp(0.0, 255.0) as u8;
                rgba[idx + 3] = (edge_aa * 255.0) as u8;
            }
        }
    }

    rgba
}

/// Encode a multi-resolution Windows `.ico` container (32-bit BGRA DIB entries)
/// from [`generate_vesper_icon_rgba`].
#[allow(dead_code)]
pub fn encode_vesper_ico(sizes: &[u32]) -> Vec<u8> {
    let entries: Vec<(u32, Vec<u8>)> = sizes
        .iter()
        .copied()
        .filter(|&s| (1..=256).contains(&s))
        .map(|s| (s, encode_dib_entry(s)))
        .collect();

    let count = entries.len() as u16;
    let header_and_dir_len = 6 + (entries.len() * 16);
    let total_len = header_and_dir_len + entries.iter().map(|(_, d)| d.len()).sum::<usize>();

    let mut out = Vec::with_capacity(total_len);

    // ICONDIR header
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type = 1 (ICO)
    out.extend_from_slice(&count.to_le_bytes());

    // ICONDIRENTRY table
    let mut offset = header_and_dir_len as u32;
    for (size, dib) in &entries {
        let dim = if *size >= 256 { 0u8 } else { *size as u8 };
        out.push(dim); // bWidth
        out.push(dim); // bHeight
        out.push(0); // bColorCount
        out.push(0); // bReserved
        out.extend_from_slice(&1u16.to_le_bytes()); // wPlanes
        out.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
        out.extend_from_slice(&(dib.len() as u32).to_le_bytes()); // dwBytesInRes
        out.extend_from_slice(&offset.to_le_bytes()); // dwImageOffset
        offset += dib.len() as u32;
    }

    // Image payloads
    for (_, dib) in entries {
        out.extend_from_slice(&dib);
    }

    out
}

#[allow(dead_code)]
fn encode_dib_entry(size: u32) -> Vec<u8> {
    let rgba = generate_vesper_icon_rgba(size);
    let xor_len = (size * size * 4) as usize;
    let and_row_bytes = (size.div_ceil(32) * 4) as usize;
    let and_len = and_row_bytes * (size as usize);

    let mut dib = Vec::with_capacity(40 + xor_len + and_len);

    // BITMAPINFOHEADER (40 bytes)
    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&(size as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // biHeight (XOR + AND)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression (BI_RGB)
    dib.extend_from_slice(&((xor_len + and_len) as u32).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    // XOR bitmap: bottom-up 32-bit BGRA
    for y in (0..size).rev() {
        for x in 0..size {
            let idx = ((y * size + x) * 4) as usize;
            dib.push(rgba[idx + 2]); // B
            dib.push(rgba[idx + 1]); // G
            dib.push(rgba[idx]); // R
            dib.push(rgba[idx + 3]); // A
        }
    }

    // AND mask: bottom-up 1-bit monochrome mask (1 = transparent, 0 = opaque)
    let mut row = vec![0u8; and_row_bytes];
    for y in (0..size).rev() {
        row.fill(0);
        for x in 0..size {
            let alpha = rgba[((y * size + x) * 4 + 3) as usize];
            if alpha == 0 {
                let byte_idx = (x / 8) as usize;
                let bit_mask = 1u8 << (7 - (x % 8));
                row[byte_idx] |= bit_mask;
            }
        }
        dib.extend_from_slice(&row);
    }

    dib
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_expected_rgba_sizes() {
        for size in [16u32, 32, 64, 128] {
            let rgba = generate_vesper_icon_rgba(size);
            assert_eq!(rgba.len(), (size * size * 4) as usize);
            // Center pixel must be opaque (inside the badge circle)
            let center = size / 2;
            let alpha = rgba[((center * size + center) * 4 + 3) as usize];
            assert_eq!(alpha, 255);
            // Top-left corner must be transparent (outside the badge circle)
            assert_eq!(rgba[3], 0);
        }
    }

    #[test]
    fn encodes_valid_multi_size_ico() {
        let sizes = [16, 32, 48, 64, 128, 256];
        let ico = encode_vesper_ico(&sizes);

        // ICONDIR header: reserved=0, type=1, count=6
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 6, 0]);
        // First entry is 16x16, 32-bit
        assert_eq!(ico[6], 16);
        assert_eq!(ico[7], 16);
        assert_eq!(u16::from_le_bytes([ico[12], ico[13]]), 32);
        // Last entry (256x256) encodes dimensions as 0x0 per ICO spec
        let last_entry = 6 + 5 * 16;
        assert_eq!(ico[last_entry], 0);
        assert_eq!(ico[last_entry + 1], 0);
    }
}
