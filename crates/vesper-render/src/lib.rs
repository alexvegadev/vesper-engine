//! Unified rendering backends for Vesper Engine.
//!
//! Combines the `wgpu` native DirectX 12 audio-reactive WGSL shader engine, the native
//! Windows Media Foundation (`IMFMediaEngine` + D3D11VA) hardware video decoder, and the
//! hardened Edge WebView2 interactive HTML/WebGL backend behind [`RenderBackend`].

pub mod backend;
pub mod shaders;
mod video_compat;
pub mod video_mf;
pub mod webview;
pub mod wgpu_engine;

use thiserror::Error;

pub use backend::{FrameMetrics, RenderBackend, SurfaceAttachSpec};
pub use shaders::{
    BuiltinShader, DEFAULT_SHADER_ID, ReactiveFrameInput, builtin_shaders, find_builtin_shader,
};
pub use video_mf::{MfVideoPlayer, VideoFrameInfo};
pub use webview::{WebView2Manager, normalize_web_wallpaper_url};
pub use wgpu_engine::{AdapterSummary, WgpuShaderBackend};

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("no compatible GPU adapter found")]
    NoAdapter,
    #[error("failed to create GPU device: {0}")]
    DeviceCreation(String),
    #[error("failed to create presentation surface for monitor {monitor_id}: {reason}")]
    SurfaceCreation { monitor_id: String, reason: String },
    #[error("unknown shader '{0}'")]
    UnknownShader(String),
    #[error("failed to load video '{path}': {reason}")]
    VideoLoad { path: String, reason: String },
    #[error("failed to load web wallpaper '{url}': {reason}")]
    WebLoad { url: String, reason: String },
    #[error("failed to load image wallpaper '{path}': {reason}")]
    ImageLoad { path: String, reason: String },
    #[error("video playback error: {0}")]
    VideoPlayback(String),
    #[error("surface acquisition error on monitor {monitor_id}: {reason}")]
    SurfaceAcquire { monitor_id: String, reason: String },
}
