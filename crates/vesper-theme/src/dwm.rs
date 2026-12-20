use std::time::{Duration, Instant};

use tracing::{debug, info, warn};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_VALUE_TYPE, RegCloseKey,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SendNotifyMessageW, WM_SETTINGCHANGE};
use windows::core::{PCWSTR, w};

const DWM_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\DWM");
const VAL_ACCENT_COLOR: PCWSTR = w!("AccentColor");
const VAL_COLORIZATION_COLOR: PCWSTR = w!("ColorizationColor");

/// Minimum squared RGB distance before broadcasting a Windows-wide `WM_SETTINGCHANGE`
/// (`ImmersiveColorSet`), avoiding Explorer/Taskbar repaint storms on tiny video color drift.
const MIN_DWM_RGB_DIST_SQ: i32 = 400; // ~20 units Euclidean distance

/// Minimum interval between consecutive automatic DWM accent broadcasts.
const MIN_DWM_SYNC_COOLDOWN: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Copy)]
struct DwmBackup {
    accent_color: Option<u32>,
    colorization_color: Option<u32>,
}

/// Safely synchronizes extracted WCAG accent colors with `HKCU\Software\Microsoft\Windows\DWM`
/// (`AccentColor` and `ColorizationColor`), backing up the user's original registry values and
/// restoring them automatically when disabled or on daemon exit.
pub struct DwmThemeSync {
    enabled: bool,
    backup: Option<DwmBackup>,
    last_synced_rgb: Option<[u8; 3]>,
    last_sync_at: Option<Instant>,
}

impl DwmThemeSync {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            backup: None,
            last_synced_rgb: None,
            last_sync_at: None,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn is_synced(&self) -> bool {
        self.enabled && self.last_synced_rgb.is_some()
    }

    /// Enable or disable Windows DWM accent synchronization.
    ///
    /// Disabling immediately restores the user's backed-up original Windows accent colors.
    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            self.restore_original();
        }
    }

    /// Apply a WCAG-verified RGB accent color to `HKCU\Software\Microsoft\Windows\DWM` if opted in.
    pub fn apply_accent(&mut self, rgb: [u8; 3]) -> bool {
        if !self.enabled {
            return false;
        }
        if let Some(prev) = self.last_synced_rgb {
            if !should_resync_accent(prev, rgb, self.last_sync_at, Instant::now()) {
                return true;
            }
        }

        if self.backup.is_none() {
            self.backup = Some(read_dwm_backup());
            debug!(backup = ?self.backup, "backed up original Windows DWM accent colors");
        }

        // Windows DWM AccentColor is 0xAABBGGRR; ColorizationColor is 0xAARRGGBB.
        let abgr = rgb_to_abgr(rgb);
        let argb = rgb_to_argb(rgb);

        match write_dwm_colors(Some(abgr), Some(argb)) {
            Ok(()) => {
                self.last_synced_rgb = Some(rgb);
                self.last_sync_at = Some(Instant::now());
                notify_immersive_color_change();
                info!(
                    hex = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]),
                    "synchronized Windows DWM accent color"
                );
                true
            }
            Err(err) => {
                warn!(error = %err, "failed to write HKCU\\Software\\Microsoft\\Windows\\DWM");
                false
            }
        }
    }

    /// Restore the user's original Windows DWM registry values if we modified them.
    pub fn restore_original(&mut self) {
        if let Some(backup) = self.backup.take() {
            if let Err(err) = write_dwm_colors(backup.accent_color, backup.colorization_color) {
                warn!(error = %err, "failed to restore original DWM accent colors");
            } else {
                notify_immersive_color_change();
                info!("restored original Windows DWM accent colors");
            }
        }
        self.last_synced_rgb = None;
        self.last_sync_at = None;
    }
}

fn rgb_distance_sq(a: [u8; 3], b: [u8; 3]) -> i32 {
    let dr = a[0] as i32 - b[0] as i32;
    let dg = a[1] as i32 - b[1] as i32;
    let db = a[2] as i32 - b[2] as i32;
    dr * dr + dg * dg + db * db
}

fn should_resync_accent(
    prev: [u8; 3],
    next: [u8; 3],
    last_sync_at: Option<Instant>,
    now: Instant,
) -> bool {
    if rgb_distance_sq(prev, next) < MIN_DWM_RGB_DIST_SQ {
        return false;
    }
    if let Some(last) = last_sync_at {
        if now.duration_since(last) < MIN_DWM_SYNC_COOLDOWN {
            return false;
        }
    }
    true
}

impl Drop for DwmThemeSync {
    fn drop(&mut self) {
        self.restore_original();
    }
}

/// Convert RGB to Windows `AccentColor` DWORD (`0xAABBGGRR`).
pub fn rgb_to_abgr(rgb: [u8; 3]) -> u32 {
    0xFF00_0000 | ((rgb[2] as u32) << 16) | ((rgb[1] as u32) << 8) | (rgb[0] as u32)
}

/// Convert RGB to Windows `ColorizationColor` DWORD (`0xAARRGGBB`).
pub fn rgb_to_argb(rgb: [u8; 3]) -> u32 {
    0xC400_0000 | ((rgb[0] as u32) << 16) | ((rgb[1] as u32) << 8) | (rgb[2] as u32)
}

fn read_dwm_backup() -> DwmBackup {
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, DWM_SUBKEY, Some(0), KEY_READ, &mut hkey) }.is_err()
    {
        return DwmBackup {
            accent_color: None,
            colorization_color: None,
        };
    }

    let accent_color = query_dword(hkey, VAL_ACCENT_COLOR);
    let colorization_color = query_dword(hkey, VAL_COLORIZATION_COLOR);
    let _ = unsafe { RegCloseKey(hkey) };

    DwmBackup {
        accent_color,
        colorization_color,
    }
}

fn query_dword(hkey: HKEY, name: PCWSTR) -> Option<u32> {
    let mut val = 0u32;
    let mut ty = REG_VALUE_TYPE::default();
    let mut len = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            name,
            None,
            Some(&mut ty),
            Some((&mut val as *mut u32).cast::<u8>()),
            Some(&mut len),
        )
    };
    if status.is_ok() && ty == REG_DWORD {
        Some(val)
    } else {
        None
    }
}

fn write_dwm_colors(accent_abgr: Option<u32>, colorization_argb: Option<u32>) -> Result<(), String> {
    let mut hkey = HKEY::default();
    unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, DWM_SUBKEY, Some(0), KEY_WRITE, &mut hkey) }
        .ok()
        .map_err(|e| format!("RegOpenKeyExW(DWM): {e}"))?;

    let mut res = Ok(());
    if let Some(abgr) = accent_abgr {
        let bytes = abgr.to_le_bytes();
        if let Err(e) = unsafe {
            RegSetValueExW(hkey, VAL_ACCENT_COLOR, Some(0), REG_DWORD, Some(&bytes)).ok()
        } {
            res = Err(format!("RegSetValueExW(AccentColor): {e}"));
        }
    }
    if res.is_ok() {
        if let Some(argb) = colorization_argb {
            let bytes = argb.to_le_bytes();
            if let Err(e) = unsafe {
                RegSetValueExW(hkey, VAL_COLORIZATION_COLOR, Some(0), REG_DWORD, Some(&bytes)).ok()
            } {
                res = Err(format!("RegSetValueExW(ColorizationColor): {e}"));
            }
        }
    }

    let _ = unsafe { RegCloseKey(hkey) };
    res
}

fn notify_immersive_color_change() {
    let param = w!("ImmersiveColorSet");
    let _ = unsafe {
        SendNotifyMessageW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(param.as_ptr() as isize),
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dword_color_packers_match_windows_abgr_and_argb_layouts() {
        let rgb = [0x1C, 0xD6, 0xAD];
        assert_eq!(rgb_to_abgr(rgb), 0xFFAD_D61C);
        assert_eq!(rgb_to_argb(rgb), 0xC41C_D6AD);
    }

    #[test]
    fn dwm_resync_suppresses_small_color_drift_and_rapid_bursts() {
        let t0 = Instant::now();
        // Tiny 4-unit drift should never trigger a broadcast
        assert!(!should_resync_accent(
            [28, 214, 173],
            [30, 212, 175],
            Some(t0),
            t0 + Duration::from_secs(10)
        ));
        // Large color shift within cooldown is deferred
        assert!(!should_resync_accent(
            [28, 214, 173],
            [240, 80, 60],
            Some(t0),
            t0 + Duration::from_secs(2)
        ));
        // Large color shift after cooldown proceeds
        assert!(should_resync_accent(
            [28, 214, 173],
            [240, 80, 60],
            Some(t0),
            t0 + Duration::from_secs(5)
        ));
    }
}
