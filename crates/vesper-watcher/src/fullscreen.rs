use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;

use vesper_protocol::WatcherPolicy;
use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible,
};
use windows::core::PWSTR;

/// Result of inspecting the desktop for exclusive or borderless fullscreen workloads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FullscreenDetection {
    pub active: bool,
    pub source: Option<String>,
}

impl FullscreenDetection {
    pub fn inactive() -> Self {
        Self {
            active: false,
            source: None,
        }
    }
}

/// Explorer / Windows shell window classes that should never trigger fullscreen pause.
const IGNORED_SHELL_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "TaskListThumbnailWnd",
    "MultitaskingViewFrame",
];

/// Windows shell host processes whose overlay/start/search windows should not trigger pause.
const IGNORED_SHELL_PROCESSES: &[&str] = &[
    "explorer.exe",
    "searchhost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "lockapp.exe",
];

/// Check whether an exclusive fullscreen D3D app or borderless fullscreen foreground window is active.
pub fn detect_fullscreen(policy: &WatcherPolicy, own_pid: u32) -> FullscreenDetection {
    // Signal 1: SHQueryUserNotificationState (catches exclusive Direct3D / Vulkan fullscreen).
    if let Ok(state) = unsafe { SHQueryUserNotificationState() } {
        if state == QUNS_RUNNING_D3D_FULL_SCREEN {
            return FullscreenDetection {
                active: true,
                source: Some("d3d_exclusive".into()),
            };
        }
        if policy.pause_on_quns_busy && state == QUNS_BUSY {
            return FullscreenDetection {
                active: true,
                source: Some("quns_busy".into()),
            };
        }
    }

    // Signal 2: Foreground window inspection (catches Borderless Windowed games and fullscreen videos).
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_invalid() {
        return FullscreenDetection::inactive();
    }

    if !unsafe { IsWindowVisible(fg) }.as_bool() || unsafe { IsIconic(fg) }.as_bool() {
        return FullscreenDetection::inactive();
    }

    // Skip our own daemon process before touching DWM or process handles.
    let mut pid: u32 = 0;
    let _ = unsafe { GetWindowThreadProcessId(fg, Some(&mut pid)) };
    if pid == own_pid || pid == 0 {
        return FullscreenDetection::inactive();
    }

    // Fast geometry short-circuit: ~95% of desktop windows do not cover the full monitor.
    // Check bounds BEFORE calling expensive DWM cloak, GetClassNameW, or OpenProcess syscalls.
    let Some(win_rect) = get_visible_window_rect(fg) else {
        return FullscreenDetection::inactive();
    };
    let Some(mon_info) = get_monitor_info_for_window(fg) else {
        return FullscreenDetection::inactive();
    };
    if !rect_covers_monitor(win_rect, mon_info.rcMonitor) {
        return FullscreenDetection::inactive();
    }

    // Skip DWM-cloaked UWP/suspended windows (they are invisible even though IsWindowVisible is true).
    if is_window_cloaked(fg) {
        return FullscreenDetection::inactive();
    }

    let class_name = get_class_name(fg);
    if is_ignored_shell_class(&class_name) {
        return FullscreenDetection::inactive();
    }

    let process_name = query_process_basename_cached(pid);
    if let Some(ref exe) = process_name {
        if is_ignored_process(exe, &policy.ignore_processes) {
            return FullscreenDetection::inactive();
        }
    }

    let label = process_name
        .map(|exe| format!("borderless:{exe}"))
        .unwrap_or_else(|| format!("borderless:{class_name}"));
    FullscreenDetection {
        active: true,
        source: Some(label),
    }
}

/// Pure helper: check whether a window rectangle covers the full monitor bounds (within 2px tolerance).
///
/// Note that ordinary maximized windows on monitors with a visible taskbar only cover `rcWork`
/// (leaving ~40–48px uncovered), whereas borderless fullscreen games cover the full `rcMonitor`.
pub fn rect_covers_monitor(win: RECT, monitor: RECT) -> bool {
    const TOLERANCE: i32 = 2;
    let win_w = win.right - win.left;
    let win_h = win.bottom - win.top;
    let mon_w = monitor.right - monitor.left;
    let mon_h = monitor.bottom - monitor.top;
    if win_w <= 0 || win_h <= 0 || mon_w <= 0 || mon_h <= 0 {
        return false;
    }

    win.left <= monitor.left + TOLERANCE
        && win.top <= monitor.top + TOLERANCE
        && win.right >= monitor.right - TOLERANCE
        && win.bottom >= monitor.bottom - TOLERANCE
}

fn is_ignored_shell_class(class_name: &str) -> bool {
    IGNORED_SHELL_CLASSES
        .iter()
        .any(|c| c.eq_ignore_ascii_case(class_name))
}

fn is_ignored_process(exe: &str, user_ignored: &[String]) -> bool {
    IGNORED_SHELL_PROCESSES
        .iter()
        .any(|p| p.eq_ignore_ascii_case(exe))
        || user_ignored.iter().any(|p| p.eq_ignore_ascii_case(exe))
}

fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let res = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast::<c_void>(),
            size_of::<u32>() as u32,
        )
    };
    res.is_ok() && cloaked != 0
}

fn get_visible_window_rect(hwnd: HWND) -> Option<RECT> {
    let mut extended = RECT::default();
    let dwm_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut extended as *mut RECT).cast::<c_void>(),
            size_of::<RECT>() as u32,
        )
    };
    if dwm_ok.is_ok() {
        return Some(extended);
    }

    let mut fallback = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut fallback) }.ok()?;
    Some(fallback)
}

fn get_monitor_info_for_window(hwnd: HWND) -> Option<MONITORINFO> {
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if hmon.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool() {
        Some(info)
    } else {
        None
    }
}

fn get_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

thread_local! {
    static LAST_PID_BASENAME: RefCell<(u32, Option<String>)> = const { RefCell::new((0, None)) };
}

fn query_process_basename_cached(pid: u32) -> Option<String> {
    LAST_PID_BASENAME.with(|cache| {
        let mut guard = cache.borrow_mut();
        if guard.0 == pid {
            return guard.1.clone();
        }
        let name = query_process_basename(pid);
        *guard = (pid, name.clone());
        name
    })
}

fn query_process_basename(pid: u32) -> Option<String> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    let _ = unsafe { CloseHandle(handle) };
    ok.ok()?;
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    Path::new(&full)
        .file_name()
        .and_then(|n| n.to_str())
        .map(ToString::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_borderless_fullscreen_vs_normal_maximized_window() {
        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };

        // Borderless game covering entire monitor
        assert!(rect_covers_monitor(
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080
            },
            monitor
        ));

        // Normal maximized window leaving a 48px taskbar uncovered
        assert!(!rect_covers_monitor(
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1032
            },
            monitor
        ));

        // Secondary monitor at negative X coordinate
        let left_monitor = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        assert!(rect_covers_monitor(
            RECT {
                left: -1920,
                top: 0,
                right: 0,
                bottom: 1080
            },
            left_monitor
        ));
    }

    #[test]
    fn ignores_shell_classes_and_user_excluded_processes() {
        assert!(is_ignored_shell_class("Progman"));
        assert!(is_ignored_shell_class("WorkerW"));
        assert!(is_ignored_shell_class("Shell_TrayWnd"));
        assert!(!is_ignored_shell_class("UnrealWindow"));

        let user_ignored = vec!["Rainmeter.exe".to_string()];
        assert!(is_ignored_process("rainmeter.exe", &user_ignored));
        assert!(is_ignored_process("explorer.exe", &user_ignored));
        assert!(!is_ignored_process("Cyberpunk2077.exe", &user_ignored));
    }
}
