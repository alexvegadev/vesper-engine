//! Shared IPC protocol, configuration models, and domain types for Vesper Engine.

pub mod ipc;
pub mod types;

pub use ipc::{
    DEFAULT_PIPE_NAME, PROTOCOL_VERSION, Request, RequestEnvelope, Response, ResponseEnvelope,
    decode_line, encode_line, pipe_path,
};
pub use types::{
    BatteryPolicy, DaemonStatus, HostMode, MonitorId, MonitorInfo, PauseReason, Rect, ShaderInfo,
    TargetMonitor, TopologyKind, VideoFit, WallpaperAssignment, WallpaperSource, WatcherPolicy,
    WatcherStatus,
};
