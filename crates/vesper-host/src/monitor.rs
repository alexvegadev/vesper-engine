use std::mem::size_of;

use vesper_protocol::{MonitorId, MonitorInfo, Rect};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::BOOL;

use crate::HostError;
use crate::dpi::{dpi_to_scale_percent, get_monitor_dpi};

/// Enumerate all active monitors in virtual-desktop physical pixel coordinates.
pub fn enumerate_monitors() -> Result<Vec<MonitorInfo>, HostError> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    let ptr = &mut monitors as *mut Vec<MonitorInfo> as isize;

    let ok = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_proc),
            LPARAM(ptr),
        )
    };

    if !ok.as_bool() && monitors.is_empty() {
        return Err(HostError::NoMonitorsFound);
    }

    // Stable deterministic ordering: primary first, then left-to-right, top-to-bottom.
    monitors.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| a.bounds.x.cmp(&b.bounds.x))
            .then_with(|| a.bounds.y.cmp(&b.bounds.y))
            .then_with(|| a.device_name.cmp(&b.device_name))
    });

    if monitors.is_empty() {
        return Err(HostError::NoMonitorsFound);
    }

    Ok(monitors)
}

unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _clip: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let monitors = unsafe { &mut *(lparam.0 as *mut Vec<MonitorInfo>) };

    let mut info = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: size_of::<MONITORINFOEXW>() as u32,
            ..Default::default()
        },
        ..Default::default()
    };

    let ok = unsafe {
        GetMonitorInfoW(
            hmonitor,
            (&mut info.monitorInfo) as *mut MONITORINFO,
        )
    };
    if !ok.as_bool() {
        return BOOL(1);
    }

    let raw_name = &info.szDevice;
    let nul_pos = raw_name
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(raw_name.len());
    let device_name = String::from_utf16_lossy(&raw_name[..nul_pos]);

    let bounds = rect_from_win32(info.monitorInfo.rcMonitor);
    let work_area = rect_from_win32(info.monitorInfo.rcWork);
    let (dpi_x, dpi_y) = get_monitor_dpi(hmonitor);
    let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;

    monitors.push(MonitorInfo {
        id: MonitorId::new(device_name.clone()),
        device_name,
        bounds,
        work_area,
        dpi_x,
        dpi_y,
        scale_percent: dpi_to_scale_percent(dpi_x),
        is_primary,
    });

    BOOL(1)
}

fn rect_from_win32(r: RECT) -> Rect {
    Rect {
        x: r.left,
        y: r.top,
        width: (r.right - r.left).max(0) as u32,
        height: (r.bottom - r.top).max(0) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_negative_virtual_desktop_rect() {
        let r = rect_from_win32(RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        });
        assert_eq!(r.x, -1920);
        assert_eq!(r.y, 0);
        assert_eq!(r.width, 1920);
        assert_eq!(r.height, 1080);
    }
}
