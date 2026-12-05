use raw_window_handle::{RawDisplayHandle, RawWindowHandle};
use vesper_protocol::{MonitorId, WallpaperSource};

use crate::RenderError;

/// Raw Win32 window/display handles needed to bind a rendering surface to a monitor.
#[derive(Debug, Clone)]
pub struct SurfaceAttachSpec {
    pub monitor_id: MonitorId,
    pub raw_display_handle: RawDisplayHandle,
    pub raw_window_handle: RawWindowHandle,
    pub width: u32,
    pub height: u32,
    pub source: WallpaperSource,
}

/// Metrics returned after rendering a frame tick.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameMetrics {
    pub surfaces_presented: usize,
    pub video_frames_decoded: usize,
    pub skipped_paused: bool,
}

/// Unified interface implemented by every Vesper rendering backend
/// (`wgpu` shaders, hardware video decoder, and embedded WebView2).
pub trait RenderBackend {
    /// Human-readable backend identifier (e.g. `"wgpu-composite"`).
    fn backend_name(&self) -> &'static str;

    /// Pause rendering/decoding immediately so GPU submission and hardware video decoding stop.
    fn pause(&mut self);

    /// Resume rendering/decoding.
    fn resume(&mut self);

    /// Whether the backend is currently paused.
    fn is_paused(&self) -> bool;

    /// Resize a monitor surface in physical pixels.
    fn resize(&mut self, monitor_id: &MonitorId, width: u32, height: u32);

    /// Set playback audio volume in `[0.0, 1.0]`.
    fn set_volume(&mut self, volume: f32);

    /// Mute or unmute playback audio.
    fn set_muted(&mut self, muted: bool);

    /// Render and present one frame across all active monitor surfaces.
    fn render_frame(&mut self, elapsed_secs: f32, delta_secs: f32) -> Result<FrameMetrics, RenderError>;
}
