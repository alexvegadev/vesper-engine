//! Win32 Resource Watcher for Vesper Engine.
//!
//! Combines `SHQueryUserNotificationState`, foreground window bounds inspection
//! (`DWMWA_EXTENDED_FRAME_BOUNDS` vs `GetMonitorInfoW`), power/battery state
//! (`GetSystemPowerStatus`), and session lock / display power signals into a
//! deterministic resource-control policy.

pub mod fullscreen;
pub mod power;

use std::time::{Duration, Instant};

use vesper_protocol::{BatteryPolicy, WatcherPolicy, WatcherStatus};

pub use fullscreen::{FullscreenDetection, detect_fullscreen};
pub use power::{PowerSnapshot, query_power_status};

/// Output of evaluating the current system signals against [`WatcherPolicy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatcherDecision {
    pub pause_fullscreen: bool,
    pub pause_session_lock: bool,
    pub pause_battery_saver: bool,
    pub pause_display_off: bool,
    pub effective_fps: u32,
}

/// Pure, unit-testable policy evaluation function.
pub fn evaluate_policy(
    policy: &WatcherPolicy,
    base_target_fps: u32,
    fullscreen: &FullscreenDetection,
    power: &PowerSnapshot,
    session_locked: bool,
    display_off: bool,
) -> WatcherDecision {
    let pause_fullscreen = policy.pause_on_fullscreen && fullscreen.active;
    let pause_session_lock = policy.pause_on_session_lock && session_locked;
    let pause_display_off = display_off;

    let on_battery = power.ac_power == Some(false);
    let (pause_battery_saver, effective_fps) = match policy.battery_policy {
        BatteryPolicy::Pause => {
            let should_pause = on_battery || power.battery_saver_active;
            (should_pause, base_target_fps)
        }
        BatteryPolicy::ThrottleFps(throttled_fps) => {
            if power.battery_saver_active {
                (true, throttled_fps.clamp(1, base_target_fps))
            } else if on_battery {
                (false, throttled_fps.clamp(1, base_target_fps))
            } else {
                (false, base_target_fps)
            }
        }
        BatteryPolicy::Ignore => (false, base_target_fps),
    };

    WatcherDecision {
        pause_fullscreen,
        pause_session_lock,
        pause_battery_saver,
        pause_display_off,
        effective_fps: effective_fps.max(1),
    }
}

/// Stateful Win32 resource watcher ticked periodically by `vesper-daemon`.
pub struct Win32Watcher {
    policy: WatcherPolicy,
    own_pid: u32,
    last_poll: Instant,
    last_power_poll: Instant,
    fullscreen: FullscreenDetection,
    power: PowerSnapshot,
    session_locked: bool,
    display_off: bool,
    effective_fps: u32,
}

/// Fallback interval for polling `GetSystemPowerStatus` when no `WM_POWERBROADCAST` arrives.
const POWER_POLL_FALLBACK_INTERVAL: Duration = Duration::from_secs(15);

impl Win32Watcher {
    pub fn new(policy: WatcherPolicy, base_target_fps: u32) -> Self {
        let own_pid = std::process::id();
        let now = Instant::now();
        let power = query_power_status();
        let fullscreen = detect_fullscreen(&policy, own_pid);
        let decision = evaluate_policy(
            &policy,
            base_target_fps,
            &fullscreen,
            &power,
            false,
            false,
        );

        Self {
            policy,
            own_pid,
            last_poll: now,
            last_power_poll: now,
            fullscreen,
            power,
            session_locked: false,
            display_off: false,
            effective_fps: decision.effective_fps,
        }
    }

    pub fn policy(&self) -> &WatcherPolicy {
        &self.policy
    }

    pub fn set_policy(&mut self, policy: WatcherPolicy) {
        self.policy = policy;
    }

    pub fn set_session_locked(&mut self, locked: bool) {
        self.session_locked = locked;
    }

    pub fn set_display_off(&mut self, off: bool) {
        self.display_off = off;
    }

    pub fn refresh_power_now(&mut self) {
        self.power = query_power_status();
        self.last_power_poll = Instant::now();
    }

    /// Evaluate immediately using cached signals (e.g., right after an event-driven WTS or power message).
    pub fn evaluate_now(&mut self, base_target_fps: u32) -> WatcherDecision {
        let decision = evaluate_policy(
            &self.policy,
            base_target_fps,
            &self.fullscreen,
            &self.power,
            self.session_locked,
            self.display_off,
        );
        self.effective_fps = decision.effective_fps;
        decision
    }

    /// Poll fullscreen & power signals if the configured poll interval has elapsed.
    ///
    /// Returns `Some(WatcherDecision)` whenever a poll runs.
    pub fn poll_if_due(&mut self, base_target_fps: u32) -> Option<WatcherDecision> {
        let now = Instant::now();
        let need_fullscreen =
            self.policy.pause_on_fullscreen && !self.session_locked && !self.display_off;
        let fs_interval = Duration::from_millis(self.policy.poll_interval_ms.clamp(150, 2000));
        let fs_due = need_fullscreen && now.duration_since(self.last_poll) >= fs_interval;
        let power_due = now.duration_since(self.last_power_poll) >= POWER_POLL_FALLBACK_INTERVAL;

        if !fs_due && !power_due {
            return None;
        }
        if fs_due {
            self.last_poll = now;
            self.fullscreen = detect_fullscreen(&self.policy, self.own_pid);
        }
        if power_due {
            self.last_power_poll = now;
            self.power = query_power_status();
        }
        Some(self.evaluate_now(base_target_fps))
    }

    /// Exact duration until the next periodic watcher poll is due, allowing the daemon main
    /// thread to sleep in `MsgWaitForMultipleObjectsEx` without extraneous wakeups.
    pub fn time_until_next_poll(&self) -> Duration {
        let now = Instant::now();
        let power_rem = POWER_POLL_FALLBACK_INTERVAL
            .saturating_sub(now.duration_since(self.last_power_poll));
        if self.policy.pause_on_fullscreen && !self.session_locked && !self.display_off {
            let fs_interval = Duration::from_millis(self.policy.poll_interval_ms.clamp(150, 2000));
            let fs_rem = fs_interval.saturating_sub(now.duration_since(self.last_poll));
            fs_rem.min(power_rem)
        } else {
            power_rem
        }
    }

    pub fn status(&self) -> WatcherStatus {
        WatcherStatus {
            ac_power: self.power.ac_power,
            battery_percent: self.power.battery_percent,
            battery_saver_active: self.power.battery_saver_active,
            session_locked: self.session_locked,
            display_off: self.display_off,
            fullscreen_active: self.fullscreen.active,
            fullscreen_source: self.fullscreen.source.clone(),
            effective_fps: self.effective_fps,
            policy: self.policy.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_throttle_and_saver_policy() {
        let policy = WatcherPolicy {
            battery_policy: BatteryPolicy::ThrottleFps(24),
            ..Default::default()
        };
        let no_fs = FullscreenDetection::inactive();

        // On AC: full 60 FPS, not paused
        let ac = PowerSnapshot {
            ac_power: Some(true),
            battery_percent: Some(100),
            battery_saver_active: false,
        };
        let d = evaluate_policy(&policy, 60, &no_fs, &ac, false, false);
        assert!(!d.pause_battery_saver);
        assert_eq!(d.effective_fps, 60);

        // On battery (no saver): throttled to 24 FPS, not paused
        let batt = PowerSnapshot {
            ac_power: Some(false),
            battery_percent: Some(72),
            battery_saver_active: false,
        };
        let d = evaluate_policy(&policy, 60, &no_fs, &batt, false, false);
        assert!(!d.pause_battery_saver);
        assert_eq!(d.effective_fps, 24);

        // Battery Saver active: paused
        let saver = PowerSnapshot {
            ac_power: Some(false),
            battery_percent: Some(18),
            battery_saver_active: true,
        };
        let d = evaluate_policy(&policy, 60, &no_fs, &saver, false, false);
        assert!(d.pause_battery_saver);
    }

    #[test]
    fn battery_pause_policy_pauses_immediately_on_battery() {
        let policy = WatcherPolicy {
            battery_policy: BatteryPolicy::Pause,
            ..Default::default()
        };
        let batt = PowerSnapshot {
            ac_power: Some(false),
            battery_percent: Some(90),
            battery_saver_active: false,
        };
        let d = evaluate_policy(&policy, 60, &FullscreenDetection::inactive(), &batt, false, false);
        assert!(d.pause_battery_saver);
    }

    #[test]
    fn fullscreen_and_session_lock_respect_policy_flags() {
        let mut policy = WatcherPolicy::default();
        let fs = FullscreenDetection {
            active: true,
            source: Some("d3d_exclusive".into()),
        };
        let ac = PowerSnapshot {
            ac_power: Some(true),
            battery_percent: None,
            battery_saver_active: false,
        };

        let d = evaluate_policy(&policy, 60, &fs, &ac, true, true);
        assert!(d.pause_fullscreen);
        assert!(d.pause_session_lock);
        assert!(d.pause_display_off);

        policy.pause_on_fullscreen = false;
        policy.pause_on_session_lock = false;
        let d2 = evaluate_policy(&policy, 60, &fs, &ac, true, false);
        assert!(!d2.pause_fullscreen);
        assert!(!d2.pause_session_lock);
        assert!(!d2.pause_display_off);
    }
}
