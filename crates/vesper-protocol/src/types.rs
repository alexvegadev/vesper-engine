use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;

/// Stable string identifier for a display (derived from Win32 device name / monitor index).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MonitorId(pub String);

impl MonitorId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for MonitorId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Target selector for CLI/UI commands that apply per-monitor or globally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetMonitor {
    All,
    Primary,
    Id(MonitorId),
}

impl Default for TargetMonitor {
    fn default() -> Self {
        Self::All
    }
}

/// Rectangle in virtual desktop physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Metadata describing an attached display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub id: MonitorId,
    pub device_name: String,
    pub bounds: Rect,
    pub work_area: Rect,
    pub dpi_x: u32,
    pub dpi_y: u32,
    pub scale_percent: u32,
    pub is_primary: bool,
}

/// Independent reasons why rendering/playback may be paused.
///
/// Keeping reasons distinct guarantees that ending one condition (e.g., closing a fullscreen game)
/// cannot accidentally clear another active condition (e.g., manual pause or session lock).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    Manual,
    FullscreenApp,
    SessionLocked,
    BatterySaver,
    DisplayOff,
}

impl fmt::Display for PauseReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Manual => "manual",
            Self::FullscreenApp => "fullscreen_app",
            Self::SessionLocked => "session_locked",
            Self::BatterySaver => "battery_saver",
            Self::DisplayOff => "display_off",
        };
        f.write_str(label)
    }
}

/// How the daemon is currently hosting render surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostMode {
    /// Attached behind Windows desktop icons (`Progman`/`WorkerW`).
    Desktop,
    /// Standalone preview window (used for testing or fallback diagnostics).
    Windowed,
    /// Fallback when desktop attachment failed; native Windows wallpaper remains untouched.
    FallbackStatic,
}

impl fmt::Display for HostMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Desktop => f.write_str("desktop"),
            Self::Windowed => f.write_str("windowed"),
            Self::FallbackStatic => f.write_str("fallback_static"),
        }
    }
}

/// Detected Windows Explorer desktop window hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopologyKind {
    /// Windows 11 24H2+ raised desktop where `SHELLDLL_DefView` and `WorkerW` are children of `Progman`.
    Win11RaisedProgman,
    /// Classic Windows 10 / pre-24H2 Windows 11 where `WorkerW` is a top-level sibling behind the `WorkerW` owning `SHELLDLL_DefView`.
    ClassicSiblingWorkerW,
    /// Direct `Progman` child fallback when `SHELLDLL_DefView` is under `Progman` without a separate child `WorkerW`.
    ProgmanDirectChild,
    /// Desktop shell hierarchy could not be validated.
    Unsupported,
}

impl fmt::Display for TopologyKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Win11RaisedProgman => f.write_str("win11_raised_progman"),
            Self::ClassicSiblingWorkerW => f.write_str("classic_sibling_workerw"),
            Self::ProgmanDirectChild => f.write_str("progman_direct_child"),
            Self::Unsupported => f.write_str("unsupported"),
        }
    }
}

/// Aspect-ratio scaling mode for video wallpapers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoFit {
    /// Scale uniformly to fill the entire monitor, cropping overflow edges.
    #[default]
    Cover,
    /// Scale uniformly to fit inside the monitor with black bars if aspect ratios differ.
    Contain,
    /// Stretch non-uniformly to fill the monitor.
    Stretch,
}

impl fmt::Display for VideoFit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cover => f.write_str("cover"),
            Self::Contain => f.write_str("contain"),
            Self::Stretch => f.write_str("stretch"),
        }
    }
}

/// Visual wallpaper source assigned to a display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WallpaperSource {
    Shader {
        id: String,
    },
    Video {
        path: String,
        #[serde(default)]
        fit: VideoFit,
        #[serde(default = "default_true")]
        muted: bool,
    },
    Web {
        /// Local HTML file path or HTTPS URL rendered via Edge WebView2.
        url: String,
        #[serde(default = "default_true")]
        muted: bool,
    },
    Image {
        /// Local PNG, JPEG, or WebP wallpaper rendered natively via `wgpu`.
        path: String,
        #[serde(default)]
        fit: VideoFit,
    },
}

fn default_true() -> bool {
    true
}

impl WallpaperSource {
    pub fn label(&self) -> String {
        match self {
            Self::Shader { id } => format!("shader:{id}"),
            Self::Video { path, fit, muted } => {
                let file_name = std::path::Path::new(path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(path);
                let audio = if *muted { "muted" } else { "audio" };
                format!("video:{file_name} ({fit}, {audio})")
            }
            Self::Web { url, muted } => {
                let short = std::path::Path::new(url)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(url);
                let audio = if *muted { "muted" } else { "audio" };
                format!("web:{short} ({audio})")
            }
            Self::Image { path, fit } => {
                let file_name = std::path::Path::new(path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(path);
                format!("image:{file_name} ({fit})")
            }
        }
    }
}

/// How Vesper reacts when running on battery power.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", content = "fps", rename_all = "snake_case")]
pub enum BatteryPolicy {
    /// Automatically pause rendering whenever running on battery.
    Pause,
    /// Throttle rendering FPS on battery, and pause only if Windows Battery Saver is enabled.
    ThrottleFps(u32),
    /// Do not pause or throttle on battery power.
    Ignore,
}

impl Default for BatteryPolicy {
    fn default() -> Self {
        Self::ThrottleFps(30)
    }
}

impl fmt::Display for BatteryPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pause => f.write_str("pause"),
            Self::ThrottleFps(fps) => write!(f, "throttle:{fps}fps"),
            Self::Ignore => f.write_str("ignore"),
        }
    }
}

/// Configurable Win32 Watcher resource-saving rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatcherPolicy {
    #[serde(default = "default_true")]
    pub pause_on_fullscreen: bool,
    #[serde(default)]
    pub pause_on_quns_busy: bool,
    #[serde(default = "default_true")]
    pub pause_on_session_lock: bool,
    #[serde(default)]
    pub battery_policy: BatteryPolicy,
    #[serde(default)]
    pub ignore_processes: Vec<String>,
    #[serde(default = "default_poll_interval_ms")]
    pub poll_interval_ms: u64,
}

fn default_poll_interval_ms() -> u64 {
    300
}

impl Default for WatcherPolicy {
    fn default() -> Self {
        Self {
            pause_on_fullscreen: true,
            pause_on_quns_busy: false,
            pause_on_session_lock: true,
            battery_policy: BatteryPolicy::default(),
            ignore_processes: Vec::new(),
            poll_interval_ms: default_poll_interval_ms(),
        }
    }
}

/// Live telemetry from the Win32 resource watcher.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WatcherStatus {
    pub ac_power: Option<bool>,
    pub battery_percent: Option<u8>,
    pub battery_saver_active: bool,
    pub session_locked: bool,
    pub display_off: bool,
    pub fullscreen_active: bool,
    pub fullscreen_source: Option<String>,
    pub effective_fps: u32,
    pub policy: WatcherPolicy,
}

/// Configurable WASAPI loopback and auto-mute settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioPolicy {
    #[serde(default = "default_true")]
    pub loopback_enabled: bool,
    #[serde(default = "default_true")]
    pub auto_mute_on_external_audio: bool,
    #[serde(default = "default_audible_threshold")]
    pub audible_peak_threshold: f32,
}

fn default_audible_threshold() -> f32 {
    0.015
}

impl Default for AudioPolicy {
    fn default() -> Self {
        Self {
            loopback_enabled: true,
            auto_mute_on_external_audio: true,
            audible_peak_threshold: default_audible_threshold(),
        }
    }
}

/// Live telemetry from the WASAPI audio loopback & session auto-mute subsystem.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AudioStatus {
    pub loopback_active: bool,
    pub level: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub external_audio_detected: bool,
    pub external_audio_app: Option<String>,
    pub auto_muted: bool,
    pub policy: AudioPolicy,
}

/// Configurable WCAG auto-theming & Windows DWM accent sync policy.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ThemePolicy {
    /// Explicit opt-in for writing extracted WCAG accents to `HKCU\Software\Microsoft\Windows\DWM`.
    /// Original registry values are backed up and restored on disable or daemon shutdown.
    #[serde(default)]
    pub auto_theme_dwm: bool,
}

/// Extracted dominant wallpaper accent color with WCAG 2.1 contrast metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaletteInfo {
    pub accent_rgb: [u8; 3],
    pub accent_hex: String,
    pub contrast_on_dark: f32,
    pub contrast_on_light: f32,
    pub wcag_aa_dark: bool,
    pub wcag_aa_light: bool,
    pub synced_to_dwm: bool,
}

impl Default for PaletteInfo {
    fn default() -> Self {
        Self {
            accent_rgb: [28, 214, 173],
            accent_hex: "#1CD6AD".into(),
            contrast_on_dark: 10.4,
            contrast_on_light: 1.9,
            wcag_aa_dark: true,
            wcag_aa_light: false,
            synced_to_dwm: false,
        }
    }
}

/// Metadata describing an available built-in shader or wallpaper preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShaderInfo {
    pub id: String,
    pub name: String,
    pub description: String,
}

/// Active wallpaper assignment for a single monitor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WallpaperAssignment {
    pub monitor_id: MonitorId,
    pub source: WallpaperSource,
    pub backend: String,
}

/// Windows logon auto-start registration state (`HKCU\...\Run` + `StartupApproved`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StartupStatus {
    /// True when registered in `HKCU\...\Run` and NOT disabled in Windows Task Manager Startup Apps.
    pub enabled: bool,
    /// Raw command string stored under `HKCU\...\Run\VesperEngineDaemon`, if present.
    #[serde(default)]
    pub registered_command: Option<String>,
    /// True when the registered executable path matches the current sibling `vesper-daemon.exe`.
    #[serde(default)]
    pub matches_current_exe: bool,
    /// True when Windows Task Manager / Settings → Startup Apps has explicitly disabled the entry.
    #[serde(default)]
    pub disabled_by_windows: bool,
}

/// Snapshot of the daemon's runtime state returned by `status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub protocol_version: u32,
    pub os_version: String,
    pub host_mode: HostMode,
    pub topology: TopologyKind,
    pub target_fps: u32,
    pub measured_fps: f32,
    pub frame_count: u64,
    pub gpu_adapter: String,
    pub gpu_backend: String,
    pub volume: f32,
    pub muted: bool,
    pub paused: bool,
    pub pause_reasons: BTreeSet<PauseReason>,
    #[serde(default)]
    pub watcher: WatcherStatus,
    #[serde(default)]
    pub audio: AudioStatus,
    #[serde(default)]
    pub palette: PaletteInfo,
    #[serde(default)]
    pub theme_policy: ThemePolicy,
    #[serde(default)]
    pub startup: StartupStatus,
    #[serde(default)]
    pub hotkey_label: String,
    pub monitors: Vec<MonitorInfo>,
    pub assignments: Vec<WallpaperAssignment>,
}
