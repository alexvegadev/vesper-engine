//! Native Windows Media Foundation (`IMFMediaEngine`) video decoder with D3D11VA
//! hardware acceleration (`IMFDXGIDeviceManager`).
//!
//! Uses installed Windows codecs first. An optional FFmpeg conversion lets the same
//! hardware playback path handle a local video that Windows cannot decode directly.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use tracing::{debug, info, warn};
use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE, LUID, RECT, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_FENCE_FLAG_SHARED,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_RESOURCE_MISC_SHARED,
    D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11Device5,
    ID3D11DeviceContext, ID3D11DeviceContext4, ID3D11Fence, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_SHARED_RESOURCE_READ, IDXGIAdapter, IDXGIFactory1, IDXGIResource1,
};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFAttributes, IMFDXGIDeviceManager, IMFMediaEngine,
    IMFMediaEngineClassFactory, IMFMediaEngineNotify, IMFMediaEngineNotify_Impl,
    MF_E_UNSUPPORTED_BYTESTREAM_TYPE, MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_DXGI_MANAGER,
    MF_MEDIA_ENGINE_ERR_DECODE, MF_MEDIA_ENGINE_ERR_SRC_NOT_SUPPORTED,
    MF_MEDIA_ENGINE_EVENT_CANPLAY, MF_MEDIA_ENGINE_EVENT_ENDED, MF_MEDIA_ENGINE_EVENT_ERROR,
    MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA, MF_MEDIA_ENGINE_EVENT_PAUSE,
    MF_MEDIA_ENGINE_EVENT_PLAYING, MF_MEDIA_ENGINE_REAL_TIME_MODE,
    MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_VERSION, MFARGB, MFCreateAttributes,
    MFCreateDXGIDeviceManager, MFSTARTUP_NOSOCKET, MFShutdown, MFStartup, MFVideoNormalizedRect,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{BSTR, Interface, implement};

use crate::RenderError;
use crate::video_compat::Conversion;

/// Metadata about a decoded video frame ready for GPU upload.
#[derive(Debug, Clone, Copy)]
pub struct VideoFrameInfo {
    pub width: u32,
    pub height: u32,
    pub pts_100ns: i64,
}

#[derive(Default)]
struct NotifyState {
    loaded_metadata: AtomicBool,
    can_play: AtomicBool,
    playing: AtomicBool,
    error_code: AtomicU32,
}

#[implement(IMFMediaEngineNotify)]
struct MediaEngineCallback {
    state: Arc<NotifyState>,
}

impl IMFMediaEngineNotify_Impl for MediaEngineCallback_Impl {
    fn EventNotify(&self, event: u32, param1: usize, param2: u32) -> windows::core::Result<()> {
        let ev = event as i32;
        if ev == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 {
            self.state.loaded_metadata.store(true, Ordering::Release);
            debug!("MediaFoundation: loaded metadata");
        } else if ev == MF_MEDIA_ENGINE_EVENT_CANPLAY.0 {
            self.state.can_play.store(true, Ordering::Release);
            debug!("MediaFoundation: can play");
        } else if ev == MF_MEDIA_ENGINE_EVENT_PLAYING.0 {
            self.state.playing.store(true, Ordering::Release);
            debug!("MediaFoundation: playing");
        } else if ev == MF_MEDIA_ENGINE_EVENT_PAUSE.0 {
            self.state.playing.store(false, Ordering::Release);
        } else if ev == MF_MEDIA_ENGINE_EVENT_ENDED.0 {
            debug!("MediaFoundation: ended (looping)");
        } else if ev == MF_MEDIA_ENGINE_EVENT_ERROR.0 {
            let code = (param1 as u32).max(1);
            self.state.error_code.store(code, Ordering::Release);
            warn!(
                mf_error = param1,
                hr = format_args!("0x{param2:08X}"),
                "MediaFoundation playback error event"
            );
        }
        Ok(())
    }
}

/// Palette downsample dimensions (`64×36` BGRA8 = 9 KB) used in zero-copy GPU interop mode
/// so dominant accent extraction never maps a full 4K video frame to CPU memory.
pub const PALETTE_SAMPLE_WIDTH: u32 = 64;
pub const PALETTE_SAMPLE_HEIGHT: u32 = 36;

struct OwnedNtHandle(HANDLE);

impl Drop for OwnedNtHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// Zero-copy shared GPU frame surface + fence exported as NT handles for DX12 import.
struct SharedZeroCopyPool {
    width: u32,
    height: u32,
    rt_texture: ID3D11Texture2D,
    texture_nt_handle: OwnedNtHandle,
    fence: ID3D11Fence,
    fence_nt_handle: OwnedNtHandle,
    context4: ID3D11DeviceContext4,
    fence_value: u64,
    palette_rt: ID3D11Texture2D,
    palette_staging: ID3D11Texture2D,
}

/// Result of a zero-copy GPU video frame tick.
#[derive(Debug, Clone, Copy)]
pub struct ZeroCopyFrameReady {
    pub info: VideoFrameInfo,
    /// Non-zero when the shared texture/fence handles were newly created (or resized) and must
    /// be re-imported into DX12 via `ID3D12Device::OpenSharedHandle`.
    pub handles_changed: bool,
    pub texture_nt_handle: isize,
    pub fence_nt_handle: isize,
    pub fence_value: u64,
}

struct FrameSurfacePool {
    width: u32,
    height: u32,
    rt_texture: ID3D11Texture2D,
    staging_textures: [ID3D11Texture2D; 2],
    write_idx: usize,
    primed: bool,
}

/// Shared D3D11 hardware video device reused across all active [`MfVideoPlayer`] streams
/// so multi-monitor video wallpapers do not spin up duplicate D3D11 devices.
#[derive(Clone)]
pub struct SharedD3d11VideoDevice {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    hw_accel: bool,
}

impl SharedD3d11VideoDevice {
    pub fn new() -> Result<Self, String> {
        Self::for_adapter_luid(None)
    }

    /// Create a D3D11 video device pinned to a specific DXGI adapter LUID (matching `wgpu`'s DX12
    /// GPU so zero-copy NT-handle texture & fence sharing works across D3D11VA and DX12).
    pub fn for_adapter_luid(target_luid: Option<(u32, i32)>) -> Result<Self, String> {
        let (device, context, hw_accel) = create_d3d11_video_device(target_luid)?;
        Ok(Self {
            device,
            context,
            hw_accel,
        })
    }
}

struct StagingUnmapGuard<'a> {
    context: &'a ID3D11DeviceContext,
    texture: &'a ID3D11Texture2D,
}

impl Drop for StagingUnmapGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            self.context.Unmap(self.texture, 0);
        }
    }
}

enum Playback {
    Original,
    Converting(Conversion),
    Compatible,
    Failed,
}

impl Playback {
    fn can_recover(&self, code: u32) -> bool {
        matches!(self, Self::Original)
            && (code == MF_MEDIA_ENGINE_ERR_SRC_NOT_SUPPORTED.0 as u32
                || code == MF_MEDIA_ENGINE_ERR_DECODE.0 as u32)
    }
}

/// Hardware-accelerated Media Foundation video player backed by D3D11VA (`IMFDXGIDeviceManager`).
pub struct MfVideoPlayer {
    path: PathBuf,
    playback: Playback,
    d3d11_device: ID3D11Device,
    d3d11_context: ID3D11DeviceContext,
    _dxgi_manager: IMFDXGIDeviceManager,
    engine: IMFMediaEngine,
    notify_state: Arc<NotifyState>,
    hw_accel: bool,
    paused: bool,
    muted: bool,
    volume: f32,
    last_pts: Option<i64>,
    pool: Option<FrameSurfacePool>,
    shared_pool: Option<SharedZeroCopyPool>,
    zero_copy_supported: bool,
}

impl MfVideoPlayer {
    /// Open and start looping a local video file via Windows Media Foundation + D3D11VA.
    pub fn open(path: impl AsRef<Path>, volume: f32, muted: bool) -> Result<Self, RenderError> {
        Self::open_with_device(path, volume, muted, None)
    }

    /// Open a local video file while reusing an existing [`SharedD3d11VideoDevice`].
    pub fn open_with_device(
        path: impl AsRef<Path>,
        volume: f32,
        muted: bool,
        shared_device: Option<&SharedD3d11VideoDevice>,
    ) -> Result<Self, RenderError> {
        let raw_path = path.as_ref();
        if !raw_path.exists() {
            return Err(RenderError::VideoLoad {
                path: raw_path.display().to_string(),
                reason: "file does not exist".into(),
            });
        }
        let canonical = normalize_windows_path(raw_path).map_err(|err| RenderError::VideoLoad {
            path: raw_path.display().to_string(),
            reason: err.to_string(),
        })?;

        init_com_and_mf().map_err(|reason| RenderError::VideoLoad {
            path: canonical.display().to_string(),
            reason,
        })?;

        let (d3d11_device, d3d11_context, hw_accel) = match shared_device {
            Some(shared) => (shared.device.clone(), shared.context.clone(), shared.hw_accel),
            None => create_d3d11_video_device(None).map_err(|e| {
                let _ = unsafe { MFShutdown() };
                RenderError::VideoLoad {
                    path: canonical.display().to_string(),
                    reason: format!("D3D11 video device init failed: {e}"),
                }
            })?,
        };

        let (dxgi_manager, engine, notify_state) =
            create_media_engine(&d3d11_device).map_err(|e| {
                let _ = unsafe { MFShutdown() };
                RenderError::VideoLoad {
                    path: canonical.display().to_string(),
                    reason: format!("IMFMediaEngine init failed: {e}"),
                }
            })?;

        let player = Self {
            path: canonical,
            playback: Playback::Original,
            d3d11_device,
            d3d11_context,
            _dxgi_manager: dxgi_manager,
            engine,
            notify_state,
            hw_accel,
            paused: false,
            muted,
            volume: volume.clamp(0.0, 1.0),
            last_pts: None,
            pool: None,
            shared_pool: None,
            zero_copy_supported: hw_accel,
        };
        if let Err(err) = player.load_source(&player.path) {
            if err.code() != MF_E_UNSUPPORTED_BYTESTREAM_TYPE {
                return Err(RenderError::VideoLoad {
                    path: player.path.display().to_string(),
                    reason: format!("SetSource failed: {err}"),
                });
            }
            player.notify_state.error_code.store(
                MF_MEDIA_ENGINE_ERR_SRC_NOT_SUPPORTED.0 as u32,
                Ordering::Release,
            );
        }
        info!(path = %player.path.display(), hw_accel, muted, "opened Media Foundation video wallpaper");
        Ok(player)
    }

    fn load_source(&self, path: &Path) -> windows::core::Result<()> {
        let url = BSTR::from(path.to_string_lossy().as_ref());
        unsafe {
            let _ = self.engine.SetLoop(true);
            let _ = self.engine.SetAutoPlay(true);
            let _ = self.engine.SetMuted(self.muted);
            let _ = self.engine.SetVolume(self.volume as f64);
            self.engine.SetSource(&url)?;
            let _ = self.engine.Load();
            let _ = self.engine.Play();
        }
        Ok(())
    }

    pub(crate) fn failed(&self) -> bool {
        matches!(self.playback, Playback::Failed)
    }

    pub(crate) fn can_share_frames(&self) -> bool {
        self.zero_copy_supported
    }

    fn start_conversion(&mut self) -> Result<(), RenderError> {
        let _ = unsafe { self.engine.Pause() };
        info!(path = %self.path.display(), "trying a compatible H.264 copy");
        self.playback = Playback::Converting(
            Conversion::start(&self.path)
                .map_err(|err| RenderError::VideoPlayback(err.to_string()))?,
        );
        Ok(())
    }

    // Both upload paths share one recovery attempt per stream. A failed conversion
    // must never cause another FFmpeg process to be launched on every frame.
    fn next_frame(&mut self) -> Result<Option<(i64, u32, u32)>, RenderError> {
        if self.paused || self.failed() {
            return Ok(None);
        }
        let result = self.tick();
        if let Err(err) = &result {
            self.playback = Playback::Failed;
            let _ = unsafe { self.engine.Pause() };
            warn!(path = %self.path.display(), error = %err, "video decoder stopped");
        }
        result
    }

    fn tick(&mut self) -> Result<Option<(i64, u32, u32)>, RenderError> {
        if let Playback::Converting(job) = &self.playback {
            let Some(copy) = job
                .poll()
                .map_err(|err| RenderError::VideoPlayback(err.to_string()))?
            else {
                return Ok(None);
            };
            // A new callback isolates any late events from the rejected source.
            let (manager, engine, notify) =
                create_media_engine(&self.d3d11_device).map_err(RenderError::VideoPlayback)?;
            let _ = unsafe { self.engine.Shutdown() };
            self.engine = engine;
            self._dxgi_manager = manager;
            self.notify_state = notify;
            self.last_pts = None;
            self.pool = None;
            self.shared_pool = None;
            self.playback = Playback::Compatible;
            self.load_source(&copy)
                .map_err(|err| RenderError::VideoPlayback(err.to_string()))?;
            info!(path = %self.path.display(), "using compatible H.264 copy");
            return Ok(None);
        }

        // Some MP4s with an unsupported video track still start playing audio.
        let error = self.error_code().or_else(|| {
            (self.last_pts.is_none()
                && self.notify_state.can_play.load(Ordering::Acquire)
                && !unsafe { self.engine.HasVideo() }.as_bool())
            .then_some(MF_MEDIA_ENGINE_ERR_SRC_NOT_SUPPORTED.0 as u32)
        });
        if let Some(code) = error {
            if self.playback.can_recover(code) {
                self.start_conversion()?;
                return Ok(None);
            }
            return Err(RenderError::VideoPlayback(format!(
                "Media Foundation error code {code}"
            )));
        }
        let Ok(pts) = (unsafe { self.engine.OnVideoStreamTick() }) else {
            return Ok(None);
        };
        if pts < 0 || self.last_pts == Some(pts) {
            return Ok(None);
        }
        Ok(self.native_size().map(|(w, h)| (pts, w, h)))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_hardware_accelerated(&self) -> bool {
        self.hw_accel
    }

    pub fn error_code(&self) -> Option<u32> {
        let code = self.notify_state.error_code.load(Ordering::Acquire);
        (code != 0).then_some(code)
    }

    pub fn is_ready(&self) -> bool {
        self.notify_state.loaded_metadata.load(Ordering::Acquire)
            || self.notify_state.can_play.load(Ordering::Acquire)
    }

    pub fn native_size(&self) -> Option<(u32, u32)> {
        let mut w = 0u32;
        let mut h = 0u32;
        if unsafe { self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h)) }.is_ok()
            && w > 0
            && h > 0
        {
            Some((w, h))
        } else {
            None
        }
    }

    pub fn pause(&mut self) {
        if !self.paused {
            self.paused = true;
            let _ = unsafe { self.engine.Pause() };
        }
    }

    pub fn resume(&mut self) {
        if self.paused {
            self.paused = false;
            if matches!(self.playback, Playback::Original | Playback::Compatible) {
                let _ = unsafe { self.engine.Play() };
            }
        }
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        let _ = unsafe { self.engine.SetVolume(self.volume as f64) };
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        let _ = unsafe { self.engine.SetMuted(muted) };
    }

    pub fn disable_zero_copy(&mut self) {
        self.zero_copy_supported = false;
        self.shared_pool = None;
    }

    /// Zero-copy GPU-only video frame tick for DX12 interop.
    ///
    /// Blits the decoded frame directly into a DXGI shared NT-handle D3D11 texture and signals
    /// a shared `ID3D11Fence` (zero `CopyResource` to staging, zero `Map()`, zero PCIe round-trip).
    /// When `sample_palette` is `true`, hardware-downscales into a tiny `64×36` (9 KB) buffer
    /// and invokes `on_palette(bytes, row_pitch)` for dominant WCAG accent extraction.
    ///
    /// Returns `Ok(None)` when no new frame is due, or `Err` if zero-copy isn't supported so
    /// the caller can seamlessly fall back to [`Self::poll_frame_mapped`].
    pub fn poll_frame_zero_copy<F>(
        &mut self,
        sample_palette: bool,
        mut on_palette: F,
    ) -> Result<Option<ZeroCopyFrameReady>, RenderError>
    where
        F: FnMut(&[u8], u32),
    {
        if !self.zero_copy_supported {
            return Err(RenderError::VideoPlayback(
                "zero-copy DX12 interop disabled".into(),
            ));
        }
        let Some((pts, w, h)) = self.next_frame()? else {
            return Ok(None);
        };

        let handles_changed = self.ensure_shared_zero_copy_pool(w, h)?;
        let pool = self
            .shared_pool
            .as_mut()
            .expect("shared_pool initialized above");

        let src_rect = MFVideoNormalizedRect {
            left: 0.0,
            top: 0.0,
            right: 1.0,
            bottom: 1.0,
        };
        let dst_rect = RECT {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        };
        let border = MFARGB {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbAlpha: 255,
        };

        pool.fence_value = pool.fence_value.wrapping_add(1).max(1);
        let fence_val = pool.fence_value;

        unsafe {
            self.engine
                .TransferVideoFrame(&pool.rt_texture, Some(&src_rect), &dst_rect, Some(&border))
                .map_err(|err| {
                    RenderError::VideoPlayback(format!("TransferVideoFrame(shared) failed: {err}"))
                })?;

            pool.context4.Signal(&pool.fence, fence_val).map_err(|err| {
                RenderError::VideoPlayback(format!("ID3D11DeviceContext4::Signal failed: {err}"))
            })?;
            self.d3d11_context.Flush();

            if sample_palette {
                let small_rect = RECT {
                    left: 0,
                    top: 0,
                    right: PALETTE_SAMPLE_WIDTH as i32,
                    bottom: PALETTE_SAMPLE_HEIGHT as i32,
                };
                if self
                    .engine
                    .TransferVideoFrame(
                        &pool.palette_rt,
                        Some(&src_rect),
                        &small_rect,
                        Some(&border),
                    )
                    .is_ok()
                {
                    self.d3d11_context
                        .CopyResource(&pool.palette_staging, &pool.palette_rt);
                    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                    if self
                        .d3d11_context
                        .Map(&pool.palette_staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                        .is_ok()
                    {
                        let _guard = StagingUnmapGuard {
                            context: &self.d3d11_context,
                            texture: &pool.palette_staging,
                        };
                        let row_bytes = (PALETTE_SAMPLE_WIDTH as usize) * 4;
                        let row_pitch = mapped.RowPitch as usize;
                        if row_pitch >= row_bytes && !mapped.pData.is_null() {
                            let valid =
                                (PALETTE_SAMPLE_HEIGHT as usize - 1) * row_pitch + row_bytes;
                            let slice =
                                std::slice::from_raw_parts(mapped.pData as *const u8, valid);
                            on_palette(slice, mapped.RowPitch);
                        }
                    }
                }
            }
        }

        self.last_pts = Some(pts);
        Ok(Some(ZeroCopyFrameReady {
            info: VideoFrameInfo {
                width: w,
                height: h,
                pts_100ns: pts,
            },
            handles_changed,
            texture_nt_handle: pool.texture_nt_handle.0.0 as isize,
            fence_nt_handle: pool.fence_nt_handle.0.0 as isize,
            fence_value: fence_val,
        }))
    }

    fn ensure_shared_zero_copy_pool(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<bool, RenderError> {
        if let Some(pool) = &self.shared_pool {
            if pool.width == width && pool.height == height {
                return Ok(false);
            }
        }

        let dev5: ID3D11Device5 = self.d3d11_device.cast().map_err(|e| {
            self.zero_copy_supported = false;
            RenderError::VideoPlayback(format!("ID3D11Device5 unavailable: {e}"))
        })?;
        let context4: ID3D11DeviceContext4 = self.d3d11_context.cast().map_err(|e| {
            self.zero_copy_supported = false;
            RenderError::VideoPlayback(format!("ID3D11DeviceContext4 unavailable: {e}"))
        })?;

        let rt_desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0)
                as u32,
        };

        let mut rt_texture = None;
        unsafe {
            self.d3d11_device
                .CreateTexture2D(&rt_desc, None, Some(&mut rt_texture))
        }
        .map_err(|e| {
            self.zero_copy_supported = false;
            RenderError::VideoPlayback(format!("CreateTexture2D(shared NT) failed: {e}"))
        })?;
        let rt_texture = rt_texture.expect("shared rt texture created");

        let dxgi_res: IDXGIResource1 = rt_texture.cast().map_err(|e| {
            self.zero_copy_supported = false;
            RenderError::VideoPlayback(format!("IDXGIResource1 cast failed: {e}"))
        })?;
        let tex_handle = unsafe {
            dxgi_res.CreateSharedHandle(None, DXGI_SHARED_RESOURCE_READ.0, None)
        }
        .map_err(|e| {
            self.zero_copy_supported = false;
            RenderError::VideoPlayback(format!("IDXGIResource1::CreateSharedHandle failed: {e}"))
        })?;

        let mut fence_opt: Option<ID3D11Fence> = None;
        unsafe { dev5.CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut fence_opt) }.map_err(|e| {
            let _ = unsafe { CloseHandle(tex_handle) };
            self.zero_copy_supported = false;
            RenderError::VideoPlayback(format!("ID3D11Device5::CreateFence failed: {e}"))
        })?;
        let fence = fence_opt.expect("shared d3d11 fence created");

        let fence_handle = unsafe { fence.CreateSharedHandle(None, GENERIC_ALL.0, None) }
            .map_err(|e| {
                let _ = unsafe { CloseHandle(tex_handle) };
                self.zero_copy_supported = false;
                RenderError::VideoPlayback(format!("ID3D11Fence::CreateSharedHandle failed: {e}"))
            })?;

        let small_rt_desc = D3D11_TEXTURE2D_DESC {
            Width: PALETTE_SAMPLE_WIDTH,
            Height: PALETTE_SAMPLE_HEIGHT,
            MiscFlags: 0,
            ..rt_desc
        };
        let small_staging_desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..small_rt_desc
        };
        let mut palette_rt = None;
        let mut palette_staging = None;
        unsafe {
            self.d3d11_device
                .CreateTexture2D(&small_rt_desc, None, Some(&mut palette_rt))
                .map_err(|e| {
                    RenderError::VideoPlayback(format!("CreateTexture2D(palette RT) failed: {e}"))
                })?;
            self.d3d11_device
                .CreateTexture2D(&small_staging_desc, None, Some(&mut palette_staging))
                .map_err(|e| {
                    RenderError::VideoPlayback(format!(
                        "CreateTexture2D(palette staging) failed: {e}"
                    ))
                })?;
        }

        self.shared_pool = Some(SharedZeroCopyPool {
            width,
            height,
            rt_texture,
            texture_nt_handle: OwnedNtHandle(tex_handle),
            fence,
            fence_nt_handle: OwnedNtHandle(fence_handle),
            context4,
            fence_value: 0,
            palette_rt: palette_rt.expect("palette rt created"),
            palette_staging: palette_staging.expect("palette staging created"),
        });

        debug!(width, height, "allocated zero-copy DXGI shared D3D11/DX12 video surface pool");
        Ok(true)
    }

    /// Check if Media Foundation has a new decoded video frame ready, hardware-blit it to BGRA8
    /// via a double-buffered D3D11 staging pool (avoiding synchronous GPU pipeline stalls), and
    /// invoke `on_frame(info, mapped_bgra_bytes, row_pitch)` directly on the mapped memory without
    /// an intermediate CPU `Vec<u8>` copy.
    ///
    /// Returns `Ok(true)` if a fresh video frame was produced and passed to `on_frame`.
    pub fn poll_frame_mapped<F>(&mut self, mut on_frame: F) -> Result<bool, RenderError>
    where
        F: FnMut(VideoFrameInfo, &[u8], u32),
    {
        let Some((pts, w, h)) = self.next_frame()? else {
            return Ok(false);
        };

        self.ensure_surface_pool(w, h)?;
        let pool = self.pool.as_mut().expect("pool initialized above");

        let src_rect = MFVideoNormalizedRect {
            left: 0.0,
            top: 0.0,
            right: 1.0,
            bottom: 1.0,
        };
        let dst_rect = RECT {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        };
        let border = MFARGB {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbAlpha: 255,
        };

        let write_idx = pool.write_idx;
        let read_idx = if pool.primed { 1 - write_idx } else { write_idx };
        pool.write_idx = 1 - write_idx;
        pool.primed = true;

        unsafe {
            self.engine
                .TransferVideoFrame(
                    &pool.rt_texture,
                    Some(&src_rect),
                    &dst_rect,
                    Some(&border),
                )
                .map_err(|err| RenderError::VideoPlayback(format!("TransferVideoFrame failed: {err}")))?;

            self.d3d11_context
                .CopyResource(&pool.staging_textures[write_idx], &pool.rt_texture);

            let read_tex = &pool.staging_textures[read_idx];
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.d3d11_context
                .Map(read_tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|err| RenderError::VideoPlayback(format!("D3D11 Map failed: {err}")))?;
            let _unmap_guard = StagingUnmapGuard {
                context: &self.d3d11_context,
                texture: read_tex,
            };

            let row_bytes = (w as usize) * 4;
            let row_pitch = mapped.RowPitch as usize;
            if row_pitch >= row_bytes && !mapped.pData.is_null() {
                let valid_bytes = (h as usize - 1) * row_pitch + row_bytes;
                let mapped_slice =
                    std::slice::from_raw_parts(mapped.pData as *const u8, valid_bytes);
                on_frame(
                    VideoFrameInfo {
                        width: w,
                        height: h,
                        pts_100ns: pts,
                    },
                    mapped_slice,
                    mapped.RowPitch,
                );
            }
        }

        self.last_pts = Some(pts);
        Ok(true)
    }

    fn ensure_surface_pool(&mut self, width: u32, height: u32) -> Result<(), RenderError> {
        if let Some(pool) = &self.pool {
            if pool.width == width && pool.height == height {
                return Ok(());
            }
        }

        let rt_desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };

        let staging_desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..rt_desc
        };

        let mut rt_texture = None;
        let mut staging_a = None;
        let mut staging_b = None;
        unsafe {
            self.d3d11_device
                .CreateTexture2D(&rt_desc, None, Some(&mut rt_texture))
                .map_err(|err| {
                    RenderError::VideoPlayback(format!("CreateTexture2D(RT) failed: {err}"))
                })?;
            self.d3d11_device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging_a))
                .map_err(|err| {
                    RenderError::VideoPlayback(format!("CreateTexture2D(staging[0]) failed: {err}"))
                })?;
            self.d3d11_device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging_b))
                .map_err(|err| {
                    RenderError::VideoPlayback(format!("CreateTexture2D(staging[1]) failed: {err}"))
                })?;
        }

        self.pool = Some(FrameSurfacePool {
            width,
            height,
            rt_texture: rt_texture.expect("rt texture created"),
            staging_textures: [
                staging_a.expect("staging[0] texture created"),
                staging_b.expect("staging[1] texture created"),
            ],
            write_idx: 0,
            primed: false,
        });

        debug!(width, height, "allocated double-buffered D3D11 video frame surface pool");
        Ok(())
    }
}

impl Drop for MfVideoPlayer {
    fn drop(&mut self) {
        let _ = unsafe { self.engine.Pause() };
        let _ = unsafe { self.engine.Shutdown() };
        self.shared_pool = None;
        self.pool = None;
        let _ = unsafe { MFShutdown() };
    }
}

fn init_com_and_mf() -> Result<(), String> {
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if hr.is_err() && hr != RPC_E_CHANGED_MODE {
        return Err(format!("CoInitializeEx failed: {hr:?}"));
    }
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }
        .map_err(|err| format!("MFStartup failed: {err}"))?;
    Ok(())
}

fn find_adapter_by_luid(target: (u32, i32)) -> Option<IDXGIAdapter> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    let target_luid = LUID {
        LowPart: target.0,
        HighPart: target.1,
    };
    let mut idx = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(idx) } {
        if let Ok(desc) = unsafe { adapter.GetDesc1() } {
            if desc.AdapterLuid.LowPart == target_luid.LowPart
                && desc.AdapterLuid.HighPart == target_luid.HighPart
            {
                return adapter.cast::<IDXGIAdapter>().ok();
            }
        }
        idx += 1;
    }
    None
}

fn create_d3d11_video_device(
    target_luid: Option<(u32, i32)>,
) -> Result<(ID3D11Device, ID3D11DeviceContext, bool), String> {
    let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;

    let matched_adapter = target_luid.and_then(find_adapter_by_luid);
    let driver_type = if matched_adapter.is_some() {
        D3D_DRIVER_TYPE_UNKNOWN
    } else {
        D3D_DRIVER_TYPE_HARDWARE
    };

    let mut device = None;
    let mut context = None;
    let hw_res = unsafe {
        D3D11CreateDevice(
            matched_adapter.as_ref(),
            driver_type,
            windows::Win32::Foundation::HMODULE::default(),
            flags,
            Some(&feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    };

    let (device, context, hw_accel) = match hw_res {
        Ok(()) => (
            device.ok_or("D3D11 hardware device missing")?,
            context.ok_or("D3D11 hardware context missing")?,
            true,
        ),
        Err(hw_err) => {
            warn!(error = %hw_err, "D3D11 hardware video device unavailable; falling back to WARP");
            let mut warp_dev = None;
            let mut warp_ctx = None;
            unsafe {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    windows::Win32::Foundation::HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&feature_levels),
                    D3D11_SDK_VERSION,
                    Some(&mut warp_dev),
                    None,
                    Some(&mut warp_ctx),
                )
            }
            .map_err(|err| format!("D3D11 WARP fallback failed: {err}"))?;
            (
                warp_dev.ok_or("D3D11 WARP device missing")?,
                warp_ctx.ok_or("D3D11 WARP context missing")?,
                false,
            )
        }
    };

    if let Ok(mt) = device.cast::<ID3D11Multithread>() {
        let _ = unsafe { mt.SetMultithreadProtected(true) };
    }

    Ok((device, context, hw_accel))
}

fn create_media_engine(
    d3d11_device: &ID3D11Device,
) -> Result<(IMFDXGIDeviceManager, IMFMediaEngine, Arc<NotifyState>), String> {
    let mut reset_token = 0u32;
    let mut manager_opt: Option<IMFDXGIDeviceManager> = None;
    unsafe { MFCreateDXGIDeviceManager(&mut reset_token, &mut manager_opt) }
        .map_err(|err| format!("MFCreateDXGIDeviceManager failed: {err}"))?;
    let dxgi_manager = manager_opt.ok_or("IMFDXGIDeviceManager was null")?;

    unsafe { dxgi_manager.ResetDevice(d3d11_device, reset_token) }
        .map_err(|err| format!("IMFDXGIDeviceManager::ResetDevice failed: {err}"))?;

    let mut attrs_opt: Option<IMFAttributes> = None;
    unsafe { MFCreateAttributes(&mut attrs_opt, 4) }
        .map_err(|err| format!("MFCreateAttributes failed: {err}"))?;
    let attrs = attrs_opt.ok_or("IMFAttributes was null")?;

    let notify_state = Arc::new(NotifyState::default());
    let callback: IMFMediaEngineNotify = MediaEngineCallback {
        state: notify_state.clone(),
    }
    .into();

    unsafe {
        attrs
            .SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &callback)
            .map_err(|err| format!("SetUnknown(CALLBACK) failed: {err}"))?;
        attrs
            .SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &dxgi_manager)
            .map_err(|err| format!("SetUnknown(DXGI_MANAGER) failed: {err}"))?;
        attrs
            .SetUINT32(
                &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
                DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
            )
            .map_err(|err| format!("SetUINT32(VIDEO_OUTPUT_FORMAT) failed: {err}"))?;
    }

    let factory: IMFMediaEngineClassFactory =
        unsafe { CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|err| format!("CoCreateInstance(MFMediaEngineClassFactory) failed: {err}"))?;

    let engine = unsafe {
        factory.CreateInstance(MF_MEDIA_ENGINE_REAL_TIME_MODE.0 as u32, &attrs)
    }
    .map_err(|err| format!("IMFMediaEngineClassFactory::CreateInstance failed: {err}"))?;

    Ok((dxgi_manager, engine, notify_state))
}

fn normalize_windows_path(path: &Path) -> std::io::Result<PathBuf> {
    let canonical = std::fs::canonicalize(path)?;
    let s = canonical.to_string_lossy();
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        Ok(PathBuf::from(stripped))
    } else {
        Ok(canonical)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_retry_codec_errors_on_the_original_source() {
        let unsupported = MF_MEDIA_ENGINE_ERR_SRC_NOT_SUPPORTED.0 as u32;
        assert!(Playback::Original.can_recover(unsupported));
        assert!(Playback::Original.can_recover(MF_MEDIA_ENGINE_ERR_DECODE.0 as u32));
        assert!(!Playback::Original.can_recover(1)); // aborted
        assert!(!Playback::Original.can_recover(5)); // encrypted
        assert!(!Playback::Compatible.can_recover(unsupported));
        assert!(!Playback::Failed.can_recover(unsupported));
    }

    #[test]
    #[ignore = "set VESPER_TEST_VIDEO to a moving local video"]
    fn local_video_decodes_visible_frames() {
        use std::time::{Duration, Instant};

        let path = std::env::var_os("VESPER_TEST_VIDEO").unwrap();
        let mut player = MfVideoPlayer::open(PathBuf::from(path), 0.0, true).unwrap();
        let start = Instant::now();
        let mut first = None;
        let mut changed = false;
        while start.elapsed() < Duration::from_secs(30) {
            player
                .poll_frame_mapped(|info, data, pitch| {
                    let pixels: Vec<_> = data
                        .chunks(pitch as usize)
                        .step_by(8)
                        .flat_map(|row| row[..info.width as usize * 4].chunks(4).step_by(8))
                        .map(|pixel| [pixel[0], pixel[1], pixel[2]])
                        .collect();
                    if pixels.iter().flatten().any(|&v| v > 30) {
                        changed = first.get_or_insert_with(|| pixels.clone()) != &pixels;
                    }
                })
                .unwrap();
            if changed {
                eprintln!(
                    "Visible motion at {:?} after {:?}",
                    player.native_size(),
                    start.elapsed()
                );
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!(
            "No visible motion, ready={}, size={:?}, pts={:?}",
            player.is_ready(),
            player.native_size(),
            player.last_pts
        );
    }

    #[test]
    fn missing_video_returns_clean_error() {
        let res = MfVideoPlayer::open(r"C:\nonexistent\vesper_missing_video_12345.mp4", 0.0, true);
        assert!(matches!(res, Err(RenderError::VideoLoad { .. })));
    }
}
