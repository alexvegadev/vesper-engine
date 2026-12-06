use std::path::Path;
use std::time::{Duration, Instant};

use tracing::debug;
use windows::Win32::Foundation::{CloseHandle, S_OK};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{Interface, PWSTR};

/// Snapshot of external audible audio session detection via `IAudioSessionManager2`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalAudioState {
    pub audible: bool,
    pub app_name: Option<String>,
}

/// Inspect active Windows audio sessions on the default render device and return whether
/// any **other** application (excluding `own_pid` and system sounds) is actively producing
/// audible sound (`peak >= audible_peak_threshold`).
pub fn detect_external_audible_session(
    own_pid: u32,
    audible_peak_threshold: f32,
) -> ExternalAudioState {
    let Ok(enumerator) = (unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) })
    else {
        return ExternalAudioState::default();
    };
    let Ok(device) = (unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }) else {
        return ExternalAudioState::default();
    };
    let Ok(manager) = (unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }) else {
        return ExternalAudioState::default();
    };
    let Ok(session_enum) = (unsafe { manager.GetSessionEnumerator() }) else {
        return ExternalAudioState::default();
    };
    let Ok(count) = (unsafe { session_enum.GetCount() }) else {
        return ExternalAudioState::default();
    };

    for idx in 0..count {
        let Ok(control) = (unsafe { session_enum.GetSession(idx) }) else {
            continue;
        };
        let Ok(state) = (unsafe { control.GetState() }) else {
            continue;
        };
        if state != AudioSessionStateActive {
            continue;
        }

        let Ok(ctrl2) = control.cast::<IAudioSessionControl2>() else {
            continue;
        };
        // Skip Windows system sounds (notification chimes, etc.)
        if unsafe { ctrl2.IsSystemSoundsSession() } == S_OK {
            continue;
        }
        let pid = unsafe { ctrl2.GetProcessId() }.unwrap_or(0);
        if pid == 0 || pid == own_pid {
            continue;
        }

        // Check actual audible peak level so muted/idle active streams don't false-trigger.
        let peak = control
            .cast::<IAudioMeterInformation>()
            .ok()
            .and_then(|meter| unsafe { meter.GetPeakValue() }.ok())
            .unwrap_or(0.0);

        if peak >= audible_peak_threshold {
            let app_name = query_process_basename(pid);
            debug!(pid, peak, app = ?app_name, "detected audible external audio session");
            return ExternalAudioState {
                audible: true,
                app_name,
            };
        }
    }

    ExternalAudioState::default()
}

/// Hysteresis-smoothed auto-mute tracker that mutes wallpaper audio immediately on external
/// playback and waits `hold_duration` of silence before restoring the user's original audio.
pub struct AutoMuteTracker {
    hold_duration: Duration,
    last_external_audio: Option<Instant>,
    auto_muted: bool,
    last_app: Option<String>,
}

impl AutoMuteTracker {
    pub fn new(hold_duration: Duration) -> Self {
        Self {
            hold_duration,
            last_external_audio: None,
            auto_muted: false,
            last_app: None,
        }
    }

    pub fn is_auto_muted(&self) -> bool {
        self.auto_muted
    }

    pub fn last_app(&self) -> Option<&str> {
        self.last_app.as_deref()
    }

    /// Pure update step driven by an `ExternalAudioState` sample.
    ///
    /// Returns `Some(new_auto_muted)` whenever the auto-mute state changes.
    pub fn update(&mut self, enabled: bool, sample: &ExternalAudioState, now: Instant) -> Option<bool> {
        let prev = self.auto_muted;

        if !enabled {
            self.auto_muted = false;
            self.last_external_audio = None;
            self.last_app = None;
        } else if sample.audible {
            self.last_external_audio = Some(now);
            self.last_app = sample.app_name.clone();
            self.auto_muted = true;
        } else if let Some(last) = self.last_external_audio {
            if now.duration_since(last) >= self.hold_duration {
                self.auto_muted = false;
                self.last_external_audio = None;
                self.last_app = None;
            }
        } else {
            self.auto_muted = false;
        }

        if self.auto_muted != prev {
            Some(self.auto_muted)
        } else {
            None
        }
    }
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
    fn auto_mute_engages_immediately_and_holds_during_brief_silence() {
        let mut tracker = AutoMuteTracker::new(Duration::from_millis(1500));
        let t0 = Instant::now();

        let audible = ExternalAudioState {
            audible: true,
            app_name: Some("spotify.exe".into()),
        };
        let silent = ExternalAudioState::default();

        // Engages immediately
        assert_eq!(tracker.update(true, &audible, t0), Some(true));
        assert!(tracker.is_auto_muted());
        assert_eq!(tracker.last_app(), Some("spotify.exe"));

        // Stays muted during 500ms gap between tracks
        assert_eq!(
            tracker.update(true, &silent, t0 + Duration::from_millis(500)),
            None
        );
        assert!(tracker.is_auto_muted());

        // Restores cleanly after hold duration expires
        assert_eq!(
            tracker.update(true, &silent, t0 + Duration::from_millis(1600)),
            Some(false)
        );
        assert!(!tracker.is_auto_muted());
        assert_eq!(tracker.last_app(), None);
    }

    #[test]
    fn disabling_auto_mute_immediately_restores_audio() {
        let mut tracker = AutoMuteTracker::new(Duration::from_secs(5));
        let t0 = Instant::now();
        tracker.update(
            true,
            &ExternalAudioState {
                audible: true,
                app_name: Some("chrome.exe".into()),
            },
            t0,
        );
        assert!(tracker.is_auto_muted());
        assert_eq!(tracker.update(false, &ExternalAudioState::default(), t0), Some(false));
        assert!(!tracker.is_auto_muted());
    }
}
