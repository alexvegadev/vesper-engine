//! Shared IPC protocol, configuration models, and domain types for Vesper Engine.

pub mod ipc;
pub mod types;

pub use ipc::{
    DEFAULT_PIPE_NAME, PROTOCOL_VERSION, Request, RequestEnvelope, Response, ResponseEnvelope,
    UiActivationCommand, decode_line, encode_line, pipe_path, ui_activation_pipe_path,
};
pub use types::{
    AudioPolicy, AudioStatus, BatteryPolicy, DaemonStatus, HostMode, MonitorId, MonitorInfo,
    PaletteInfo, PauseReason, Rect, ShaderInfo, StartupStatus, TargetMonitor, ThemePolicy,
    TopologyKind, VideoFit, WallpaperAssignment, WallpaperSource, WatcherPolicy, WatcherStatus,
};
