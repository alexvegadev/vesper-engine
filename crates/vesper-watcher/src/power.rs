use tracing::debug;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

/// Snapshot of Windows AC/battery power and Battery Saver state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PowerSnapshot {
    /// `Some(true)` on AC power, `Some(false)` on battery, `None` if unknown.
    pub ac_power: Option<bool>,
    /// Battery charge percentage `0..=100`, or `None` for desktops without a battery.
    pub battery_percent: Option<u8>,
    /// `true` when Windows Battery Saver (`SystemStatusFlag == 1`) is active.
    pub battery_saver_active: bool,
}

/// Query current system power state via `GetSystemPowerStatus`.
pub fn query_power_status() -> PowerSnapshot {
    let mut status = SYSTEM_POWER_STATUS::default();
    if let Err(err) = unsafe { GetSystemPowerStatus(&mut status) } {
        debug!(error = %err, "GetSystemPowerStatus failed");
        return PowerSnapshot::default();
    }

    let ac_power = match status.ACLineStatus {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };

    let battery_percent = if status.BatteryLifePercent <= 100 {
        Some(status.BatteryLifePercent)
    } else {
        None
    };

    let battery_saver_active = status.SystemStatusFlag != 0;

    PowerSnapshot {
        ac_power,
        battery_percent,
        battery_saver_active,
    }
}
