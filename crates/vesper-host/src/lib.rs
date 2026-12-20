//! Win32 Desktop Host for Vesper Engine.
//!
//! Handles `PerMonitorV2` DPI awareness, multi-monitor enumeration, Windows 10 and
//! Windows 11 (24H2+) `Progman`/`WorkerW` desktop attachment, Explorer restart
//! recovery (`TaskbarCreated`), and display-change notifications (`WM_DISPLAYCHANGE`).

pub mod dpi;
pub mod icon;
pub mod monitor;
pub mod startup;
pub mod window;
pub mod workerw;

use thiserror::Error;

pub use dpi::{enable_per_monitor_v2_dpi, get_monitor_dpi};
pub use icon::{encode_vesper_ico, generate_vesper_icon_rgba};
pub use monitor::enumerate_monitors;
pub use startup::{query_startup_status, resolve_daemon_exe_path, set_startup_enabled};
pub use window::{DesktopHost, HostEvent, HostSurfaceWindow, WindowedConfig};
pub use workerw::{
    DesktopAttachment, DesktopProbeReport, WindowSummary, current_os_version_string,
    probe_desktop_topology, refresh_desktop_background, resolve_desktop_attachment,
};

#[derive(Debug, Error)]
pub enum HostError {
    #[error("Win32 API error in {context}: {source}")]
    Win32 {
        context: &'static str,
        #[source]
        source: windows::core::Error,
    },
    #[error("desktop shell topology could not be validated: {reason}")]
    UnsupportedTopology { reason: String },
    #[error("no active displays were detected")]
    NoMonitorsFound,
    #[error("invalid window handle")]
    InvalidWindowHandle,
    #[error("Windows startup management unavailable: {reason}")]
    StartupUnavailable { reason: String },
}
