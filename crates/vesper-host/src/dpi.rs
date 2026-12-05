use tracing::{debug, warn};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};

/// Default Windows baseline DPI (100% scaling).
pub const BASE_DPI: u32 = 96;

/// Enable `PerMonitorV2` DPI awareness for the current process.
///
/// If the embedded application manifest already declared `PerMonitorV2`, Windows returns
/// `ERROR_ACCESS_DENIED`, which is harmless and logged at debug level.
pub fn enable_per_monitor_v2_dpi() {
    let result = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    match result {
        Ok(()) => debug!("enabled PerMonitorV2 DPI awareness at runtime"),
        Err(err) => debug!(
            error = %err,
            "SetProcessDpiAwarenessContext returned error (expected if already set via manifest)"
        ),
    }
}

/// Query effective `(dpi_x, dpi_y)` for a specific `HMONITOR`.
pub fn get_monitor_dpi(hmonitor: HMONITOR) -> (u32, u32) {
    let mut dpi_x = BASE_DPI;
    let mut dpi_y = BASE_DPI;
    let res = unsafe { GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    if let Err(err) = res {
        warn!(error = %err, "GetDpiForMonitor failed; falling back to 96 DPI");
        return (BASE_DPI, BASE_DPI);
    }
    (dpi_x.max(1), dpi_y.max(1))
}

/// Convert DPI to integer scale percentage (e.g. 96 -> 100, 144 -> 150).
pub fn dpi_to_scale_percent(dpi: u32) -> u32 {
    ((dpi as f32 / BASE_DPI as f32) * 100.0).round() as u32
}
