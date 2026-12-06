//! WCAG 2.1 dominant palette extraction and opt-in Windows DWM accent synchronization.

pub mod dwm;
pub mod wcag;

pub use dwm::DwmThemeSync;
pub use wcag::{
    build_palette_info, contrast_ratio, ensure_wcag_aa_on_dark, extract_dominant_accent_bgra,
    palette_for_shader, relative_luminance,
};
