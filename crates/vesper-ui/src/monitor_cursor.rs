use std::mem::size_of;

use iced::Point;
use vesper_protocol::MonitorId;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// Information about the monitor currently hosting the mouse cursor, used to spawn the
/// floating Quick Switcher HUD on the user's active screen.
#[derive(Debug, Clone)]
pub struct CursorMonitorInfo {
    pub monitor_id: MonitorId,
    pub work_left_px: i32,
    pub work_top_px: i32,
    pub work_width_px: i32,
    pub work_height_px: i32,
    pub scale_factor: f32,
}

impl CursorMonitorInfo {
    /// Compute the top-left logical coordinates to center a floating HUD of size
    /// `(hud_width_logical, hud_height_logical)` in the upper-middle region of this monitor.
    pub fn centered_hud_position(&self, hud_width_logical: f32, hud_height_logical: f32) -> Point {
        let scale = self.scale_factor.max(0.5);
        let hud_w_px = hud_width_logical * scale;
        let hud_h_px = hud_height_logical * scale;

        let x_px = self.work_left_px as f32 + (self.work_width_px as f32 - hud_w_px) * 0.5;
        // Position slightly above exact vertical center (Aura / Spotlight feel)
        let y_px = self.work_top_px as f32 + (self.work_height_px as f32 - hud_h_px) * 0.35;

        // iced/winit window Position::Specific uses logical coordinates relative to virtual origin.
        Point::new(x_px / scale, y_px / scale)
    }
}

/// Detect the monitor currently containing the cursor via `GetCursorPos` + `MonitorFromPoint`.
pub fn active_cursor_monitor() -> Option<CursorMonitorInfo> {
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt) }.ok()?;

    let hmonitor = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    if hmonitor.is_invalid() {
        return None;
    }

    let mut info = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: size_of::<MONITORINFOEXW>() as u32,
            ..Default::default()
        },
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(hmonitor, (&mut info.monitorInfo) as *mut MONITORINFO) }.as_bool()
    {
        return None;
    }

    let raw = &info.szDevice;
    let nul = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
    let device_name = String::from_utf16_lossy(&raw[..nul]);

    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    let _ = unsafe { GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    let scale_factor = (dpi_x.max(48) as f32) / 96.0;

    let work = info.monitorInfo.rcWork;
    Some(CursorMonitorInfo {
        monitor_id: MonitorId::new(device_name),
        work_left_px: work.left,
        work_top_px: work.top,
        work_width_px: (work.right - work.left).max(1),
        work_height_px: (work.bottom - work.top).max(1),
        scale_factor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centers_hud_on_secondary_monitor() {
        let mon = CursorMonitorInfo {
            monitor_id: MonitorId::new(r"\\.\DISPLAY2"),
            work_left_px: 1920,
            work_top_px: 0,
            work_width_px: 1360,
            work_height_px: 728,
            scale_factor: 1.0,
        };
        let pos = mon.centered_hud_position(640.0, 420.0);
        assert!((pos.x - 2280.0).abs() < 0.5);
        assert!((pos.y - 107.8).abs() < 0.5);
    }
}
