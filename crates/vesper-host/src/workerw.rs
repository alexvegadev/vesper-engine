use std::fmt;

use tracing::{debug, info, warn};
use vesper_protocol::{Rect, TopologyKind};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    InvalidateRect, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RDW_UPDATENOW,
    RedrawWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, FindWindowExW, FindWindowW, GA_PARENT, GWL_EXSTYLE,
    GetAncestor, GetClassNameW, GetShellWindow, GetWindowLongPtrW, GetWindowRect, IsWindow,
    IsWindowVisible, SMTO_NORMAL, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SendMessageTimeoutW,
    SystemParametersInfoW,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::HostError;

/// Undocumented Explorer message that ensures the `WorkerW` wallpaper host layer exists.
const WM_SPAWN_WORKER: u32 = 0x052C;

/// Minimum Windows 11 24H2 build number where Explorer introduced the raised `Progman` layout.
pub const WIN11_24H2_BUILD: u32 = 26100;

/// Summary of an Explorer window discovered during topology probing.
#[derive(Debug, Clone)]
pub struct WindowSummary {
    pub hwnd: isize,
    pub class_name: String,
    pub rect: Rect,
    pub visible: bool,
    pub ex_style: usize,
    pub has_defview_child: bool,
}

impl fmt::Display for WindowSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "HWND(0x{:X}) class={} rect={}x{}@{},{} visible={} ex_style=0x{:X}{}",
            self.hwnd,
            self.class_name,
            self.rect.width,
            self.rect.height,
            self.rect.x,
            self.rect.y,
            self.visible,
            self.ex_style,
            if self.has_defview_child {
                " [owns SHELLDLL_DefView]"
            } else {
                ""
            }
        )
    }
}

/// Full diagnostic snapshot of the Windows Explorer desktop window hierarchy.
#[derive(Debug, Clone)]
pub struct DesktopProbeReport {
    pub os_version: String,
    pub os_build: u32,
    pub topology: TopologyKind,
    pub progman: Option<WindowSummary>,
    pub defview: Option<WindowSummary>,
    pub workerw: Option<WindowSummary>,
    pub progman_children: Vec<WindowSummary>,
    pub top_level_workerw: Vec<WindowSummary>,
    pub notes: Vec<String>,
}

/// Validated Win32 attachment target for parenting wallpaper windows behind desktop icons.
#[derive(Debug, Clone, Copy)]
pub struct DesktopAttachment {
    pub topology: TopologyKind,
    pub progman: HWND,
    pub parent: HWND,
    /// When `Some`, our child window is placed immediately *behind* this sibling HWND
    /// using `SetWindowPos(hwnd, insert_after, ...)`.
    pub insert_after: Option<HWND>,
    pub workerw: Option<HWND>,
}

/// Return the true Windows OS version string via `RtlGetVersion` (unaffected by manifest lies).
pub fn current_os_version() -> windows_version::OsVersion {
    windows_version::OsVersion::current()
}

/// Human-readable Windows OS version string (e.g. `Windows 11 (10.0.26300)`).
pub fn current_os_version_string() -> String {
    let v = current_os_version();
    let marketing = if v.major == 10 && v.build >= 22000 {
        "Windows 11"
    } else if v.major == 10 {
        "Windows 10"
    } else {
        "Windows"
    };
    format!("{marketing} ({}.{}.{})", v.major, v.minor, v.build)
}

/// Probe the live Windows desktop shell topology without modifying any window styles.
///
/// When `spawn_workerw` is `true`, sends `0x052C` to `Progman` so Explorer creates its
/// `WorkerW` wallpaper layer if it has not been spawned yet.
pub fn probe_desktop_topology(spawn_workerw: bool) -> DesktopProbeReport {
    let os = current_os_version();
    let os_version = current_os_version_string();
    let mut notes = Vec::new();

    let progman_hwnd = find_window(w!("Progman")).or_else(|| {
        let shell = unsafe { GetShellWindow() };
        (!shell.is_invalid()).then_some(shell)
    });
    let Some(progman) = progman_hwnd else {
        notes.push("Progman window was not found (Explorer shell may not be running in this session).".into());
        return DesktopProbeReport {
            os_version,
            os_build: os.build,
            topology: TopologyKind::Unsupported,
            progman: None,
            defview: None,
            workerw: None,
            progman_children: Vec::new(),
            top_level_workerw: Vec::new(),
            notes,
        };
    };

    if spawn_workerw {
        spawn_workerw_layer(progman, &mut notes);
    }

    let mut report = inspect_topology(progman, os.build, os_version, notes);

    // On some builds the first 0x052C(0x0D, 0x01) message isn't enough when Explorer is fresh;
    // try classic 0x052C(0, 0) as a fallback if we still don't see a WorkerW.
    if spawn_workerw
        && report.workerw.is_none()
        && !matches!(report.topology, TopologyKind::Win11RaisedProgman | TopologyKind::ClassicSiblingWorkerW)
    {
        let mut fallback_notes = report.notes;
        fallback_notes.push("No WorkerW found after 0x052C(0x0D, 1); sending classic 0x052C(0, 0).".into());
        let mut _result: usize = 0;
        let _ = unsafe {
            SendMessageTimeoutW(
                progman,
                WM_SPAWN_WORKER,
                WPARAM(0),
                LPARAM(0),
                SMTO_NORMAL,
                1000,
                Some(&mut _result),
            )
        };
        report = inspect_topology(progman, os.build, report.os_version, fallback_notes);
    }

    report
}

/// Resolve a validated desktop attachment target behind `SHELLDLL_DefView`.
pub fn resolve_desktop_attachment() -> Result<(DesktopAttachment, DesktopProbeReport), HostError> {
    let report = probe_desktop_topology(true);

    let Some(progman_summary) = &report.progman else {
        return Err(HostError::UnsupportedTopology {
            reason: "Progman window not found".into(),
        });
    };
    let progman = HWND(progman_summary.hwnd as *mut _);

    let attachment = match report.topology {
        TopologyKind::Win11RaisedProgman => {
            let defview = report
                .defview
                .as_ref()
                .map(|w| HWND(w.hwnd as *mut _))
                .ok_or_else(|| HostError::UnsupportedTopology {
                    reason: "SHELLDLL_DefView missing in raised Progman layout".into(),
                })?;
            let workerw = report.workerw.as_ref().map(|w| HWND(w.hwnd as *mut _));

            info!(
                os = %report.os_version,
                progman = ?progman,
                defview = ?defview,
                workerw = ?workerw,
                "resolved Windows 11 24H2+ raised Progman desktop attachment"
            );

            // On Windows 11 24H2+, Progman hosts both SHELLDLL_DefView (icons) and a child
            // WorkerW (wallpaper layer). Parenting to Progman and inserting immediately behind
            // SHELLDLL_DefView places our swapchain behind desktop icons and above the static
            // wallpaper layer without breaking raised DirectComposition icons.
            DesktopAttachment {
                topology: TopologyKind::Win11RaisedProgman,
                progman,
                parent: progman,
                insert_after: Some(defview),
                workerw,
            }
        }
        TopologyKind::ClassicSiblingWorkerW => {
            let workerw = report
                .workerw
                .as_ref()
                .map(|w| HWND(w.hwnd as *mut _))
                .ok_or_else(|| HostError::UnsupportedTopology {
                    reason: "sibling WorkerW missing in classic desktop layout".into(),
                })?;

            info!(
                os = %report.os_version,
                progman = ?progman,
                workerw = ?workerw,
                "resolved classic sibling WorkerW desktop attachment"
            );

            DesktopAttachment {
                topology: TopologyKind::ClassicSiblingWorkerW,
                progman,
                parent: workerw,
                insert_after: None,
                workerw: Some(workerw),
            }
        }
        TopologyKind::ProgmanDirectChild => {
            let defview = report
                .defview
                .as_ref()
                .map(|w| HWND(w.hwnd as *mut _))
                .ok_or_else(|| HostError::UnsupportedTopology {
                    reason: "SHELLDLL_DefView missing under Progman".into(),
                })?;

            warn!(
                os = %report.os_version,
                progman = ?progman,
                defview = ?defview,
                "WorkerW not present; attaching directly under Progman behind SHELLDLL_DefView"
            );

            DesktopAttachment {
                topology: TopologyKind::ProgmanDirectChild,
                progman,
                parent: progman,
                insert_after: Some(defview),
                workerw: None,
            }
        }
        TopologyKind::Unsupported => {
            return Err(HostError::UnsupportedTopology {
                reason: report.notes.join("; "),
            });
        }
    };

    if !unsafe { IsWindow(Some(attachment.parent)) }.as_bool() {
        return Err(HostError::UnsupportedTopology {
            reason: "resolved parent HWND is no longer valid".into(),
        });
    }

    Ok((attachment, report))
}

/// Ask Explorer/Desktop Window Manager to repaint the native static wallpaper on clean teardown.
pub fn refresh_desktop_background(attachment: Option<&DesktopAttachment>) {
    if let Some(att) = attachment {
        unsafe {
            let _ = InvalidateRect(Some(att.parent), None, true);
            let _ = RedrawWindow(
                Some(att.parent),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
            );
            if let Some(workerw) = att.workerw {
                let _ = InvalidateRect(Some(workerw), None, true);
                let _ = RedrawWindow(
                    Some(workerw),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_ERASE | RDW_UPDATENOW,
                );
            }
        }
    }

    // Re-apply current desktop wallpaper (passing None tells Windows to refresh the existing one).
    let res = unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            None,
            SPIF_SENDCHANGE,
        )
    };
    if let Err(err) = res {
        debug!(error = %err, "SPI_SETDESKWALLPAPER refresh returned error (non-fatal)");
    }
}

fn spawn_workerw_layer(progman: HWND, notes: &mut Vec<String>) {
    let mut result: usize = 0;
    let send_res = unsafe {
        SendMessageTimeoutW(
            progman,
            WM_SPAWN_WORKER,
            WPARAM(0x0D),
            LPARAM(0x01),
            SMTO_NORMAL,
            1000,
            Some(&mut result),
        )
    };
    if send_res.0 == 0 {
        notes.push("SendMessageTimeoutW(0x052C, 0x0D, 1) timed out or failed.".into());
    } else {
        debug!(result, "sent 0x052C(0x0D, 1) to Progman");
    }
}

fn inspect_topology(
    progman: HWND,
    os_build: u32,
    os_version: String,
    mut notes: Vec<String>,
) -> DesktopProbeReport {
    let progman_summary = summarize_window(progman);
    let progman_children = enumerate_direct_children(progman);
    let top_level_workerw = enumerate_top_level_workerw();

    // 1. Check whether SHELLDLL_DefView is a direct child of Progman (Win11 24H2+ raised desktop or initial state).
    let defview_in_progman = find_child_window(progman, w!("SHELLDLL_DefView"));
    let workerw_in_progman = find_child_window(progman, w!("WorkerW"));

    if let Some(defview_hwnd) = defview_in_progman {
        if let Some(workerw_hwnd) = workerw_in_progman {
            if os_build >= WIN11_24H2_BUILD {
                notes.push(format!(
                    "Detected Windows 11 24H2+ raised desktop (build {os_build}): both SHELLDLL_DefView and WorkerW are children of Progman."
                ));
            } else {
                notes.push(
                    "Detected raised Progman layout: both SHELLDLL_DefView and WorkerW are children of Progman."
                        .into(),
                );
            }
            return DesktopProbeReport {
                os_version,
                os_build,
                topology: TopologyKind::Win11RaisedProgman,
                progman: Some(progman_summary),
                defview: Some(summarize_window(defview_hwnd)),
                workerw: Some(summarize_window(workerw_hwnd)),
                progman_children,
                top_level_workerw,
                notes,
            };
        }

        // Check if a classic sibling WorkerW exists even though DefView stayed under Progman
        notes.push(
            "SHELLDLL_DefView is a direct child of Progman without a child WorkerW; using Progman direct-child z-ordering."
                .into(),
        );
        return DesktopProbeReport {
            os_version,
            os_build,
            topology: TopologyKind::ProgmanDirectChild,
            progman: Some(progman_summary),
            defview: Some(summarize_window(defview_hwnd)),
            workerw: None,
            progman_children,
            top_level_workerw,
            notes,
        };
    }

    // 2. Classic Windows 10 / pre-24H2 Windows 11:
    //    Find the top-level WorkerW that hosts SHELLDLL_DefView, then locate the sibling WorkerW behind it.
    if let Some(owner) = top_level_workerw.iter().find(|w| w.has_defview_child) {
        let owner_hwnd = HWND(owner.hwnd as *mut _);
        let defview_hwnd = find_child_window(owner_hwnd, w!("SHELLDLL_DefView"));
        let sibling_workerw = find_window_after(owner_hwnd, w!("WorkerW"));

        if let Some(workerw_hwnd) = sibling_workerw {
            notes.push(
                "Detected classic Explorer desktop layout: sibling top-level WorkerW behind SHELLDLL_DefView host."
                    .into(),
            );
            return DesktopProbeReport {
                os_version,
                os_build,
                topology: TopologyKind::ClassicSiblingWorkerW,
                progman: Some(progman_summary),
                defview: defview_hwnd.map(summarize_window),
                workerw: Some(summarize_window(workerw_hwnd)),
                progman_children,
                top_level_workerw,
                notes,
            };
        }

        notes.push(
            "Found top-level WorkerW hosting SHELLDLL_DefView, but no sibling WorkerW behind it."
                .into(),
        );
        return DesktopProbeReport {
            os_version,
            os_build,
            topology: TopologyKind::Unsupported,
            progman: Some(progman_summary),
            defview: defview_hwnd.map(summarize_window),
            workerw: None,
            progman_children,
            top_level_workerw,
            notes,
        };
    }

    notes.push("Could not locate SHELLDLL_DefView under Progman or any top-level WorkerW.".into());
    DesktopProbeReport {
        os_version,
        os_build,
        topology: TopologyKind::Unsupported,
        progman: Some(progman_summary),
        defview: None,
        workerw: None,
        progman_children,
        top_level_workerw,
        notes,
    }
}

fn find_window(class_name: PCWSTR) -> Option<HWND> {
    unsafe { FindWindowW(class_name, PCWSTR::null()) }
        .ok()
        .filter(|h| !h.is_invalid())
}

fn find_child_window(parent: HWND, class_name: PCWSTR) -> Option<HWND> {
    unsafe { FindWindowExW(Some(parent), None, class_name, PCWSTR::null()) }
        .ok()
        .filter(|h| !h.is_invalid())
}

fn find_window_after(after: HWND, class_name: PCWSTR) -> Option<HWND> {
    unsafe { FindWindowExW(None, Some(after), class_name, PCWSTR::null()) }
        .ok()
        .filter(|h| !h.is_invalid())
}

fn get_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn summarize_window(hwnd: HWND) -> WindowSummary {
    let mut r = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut r) };
    let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as usize;
    let has_defview_child = find_child_window(hwnd, w!("SHELLDLL_DefView")).is_some();

    WindowSummary {
        hwnd: hwnd.0 as isize,
        class_name: get_class_name(hwnd),
        rect: Rect {
            x: r.left,
            y: r.top,
            width: (r.right - r.left).max(0) as u32,
            height: (r.bottom - r.top).max(0) as u32,
        },
        visible,
        ex_style,
        has_defview_child,
    }
}

fn enumerate_direct_children(parent: HWND) -> Vec<WindowSummary> {
    struct Ctx {
        parent: HWND,
        out: Vec<WindowSummary>,
    }

    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        let immediate_parent = unsafe { GetAncestor(hwnd, GA_PARENT) };
        if immediate_parent == ctx.parent && ctx.out.len() < 16 {
            ctx.out.push(summarize_window(hwnd));
        }
        BOOL(1)
    }

    let mut ctx = Ctx {
        parent,
        out: Vec::new(),
    };
    let _ = unsafe { EnumChildWindows(Some(parent), Some(cb), LPARAM(&mut ctx as *mut Ctx as isize)) };
    ctx.out
}

fn enumerate_top_level_workerw() -> Vec<WindowSummary> {
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = unsafe { &mut *(lparam.0 as *mut Vec<WindowSummary>) };
        if get_class_name(hwnd) == "WorkerW" {
            out.push(summarize_window(hwnd));
        }
        BOOL(1)
    }

    let mut out = Vec::new();
    let _ = unsafe { EnumWindows(Some(cb), LPARAM(&mut out as *mut Vec<WindowSummary> as isize)) };
    out
}
