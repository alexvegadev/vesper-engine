//! Native Windows Media Foundation (`IMFMediaEngine`) video decoder with D3D11VA
//! hardware acceleration (`IMFDXGIDeviceManager`).
//!
//! Decodes MP4 (H.264 / HEVC / AV1), WebM (VP9 / AV1 via Windows WebM extensions),
//! MKV, and MOV directly on the GPU via D3D11VA + D3D11 Video Processor NV12->BGRA
//! conversion, with zero external DLL dependencies.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use tracing::{debug, info, warn};
use windows::Win32::Foundation::{RECT, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFAttributes, IMFDXGIDeviceManager, IMFMediaEngine,
    IMFMediaEngineClassFactory, IMFMediaEngineNotify, IMFMediaEngineNotify_Impl, MF_MEDIA_ENGINE_CALLBACK,
    MF_MEDIA_ENGINE_DXGI_MANAGER, MF_MEDIA_ENGINE_EVENT_CANPLAY, MF_MEDIA_ENGINE_EVENT_ENDED,
    MF_MEDIA_ENGINE_EVENT_ERROR, MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA, MF_MEDIA_ENGINE_EVENT_PAUSE,
    MF_MEDIA_ENGINE_EVENT_PLAYING, MF_MEDIA_ENGINE_REAL_TIME_MODE,
    MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_VERSION, MFARGB, MFCreateAttributes,
    MFCreateDXGIDeviceManager, MFSTARTUP_NOSOCKET, MFShutdown, MFStartup, MFVideoNormalizedRect,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{BSTR, Interface, implement};

use crate::RenderError;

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

struct FrameSurfacePool {
    width: u32,
    height: u32,
    rt_texture: ID3D11Texture2D,
    staging_texture: ID3D11Texture2D,
}

/// Hardware-accelerated Media Foundation video player backed by D3D11VA (`IMFDXGIDeviceManager`).
pub struct MfVideoPlayer {
    path: PathBuf,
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
    frame_buffer: Vec<u8>,
}

impl MfVideoPlayer {
    /// Open and start looping a local video file via Windows Media Foundation + D3D11VA.
    pub fn open(path: impl AsRef<Path>, volume: f32, muted: bool) -> Result<Self, RenderError> {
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

        let (d3d11_device, d3d11_context, hw_accel) = create_d3d11_video_device().map_err(|e| {
            let _ = unsafe { MFShutdown() };
            RenderError::VideoLoad {
                path: canonical.display().to_string(),
                reason: format!("D3D11 video device init failed: {e}"),
            }
        })?;

        let (dxgi_manager, engine, notify_state) =
            create_media_engine(&d3d11_device).map_err(|e| {
                let _ = unsafe { MFShutdown() };
                RenderError::VideoLoad {
                    path: canonical.display().to_string(),
                    reason: format!("IMFMediaEngine init failed: {e}"),
                }
            })?;

        let url = BSTR::from(canonical.to_string_lossy().as_ref());
        unsafe {
            let _ = engine.SetLoop(true);
            let _ = engine.SetAutoPlay(true);
            let _ = engine.SetMuted(muted);
            let _ = engine.SetVolume(volume.clamp(0.0, 1.0) as f64);
            engine.SetSource(&url).map_err(|err| {
                let _ = engine.Shutdown();
                let _ = MFShutdown();
                RenderError::VideoLoad {
                    path: canonical.display().to_string(),
                    reason: format!("SetSource failed: {err}"),
                }
            })?;
            let _ = engine.Load();
            let _ = engine.Play();
        }

        info!(
            path = %canonical.display(),
            hw_accel,
            muted,
            "opened Media Foundation video wallpaper"
        );

        Ok(Self {
            path: canonical,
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
            frame_buffer: Vec::new(),
        })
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
            let _ = unsafe { self.engine.Play() };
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

    /// Check if Media Foundation has a new decoded video frame ready, and if so, hardware-blit it
    /// to BGRA8 and copy it into `self.frame_buffer`.
    ///
    /// Returns `Ok(Some((info, bgra_pixels)))` only when a fresh video frame was produced.
    pub fn poll_frame(&mut self) -> Result<Option<(VideoFrameInfo, &[u8])>, RenderError> {
        if self.paused {
            return Ok(None);
        }

        if let Some(code) = self.error_code() {
            return Err(RenderError::VideoPlayback(format!(
                "Media Foundation error code {code} while playing '{}'",
                self.path.display()
            )));
        }

        let pts = match unsafe { self.engine.OnVideoStreamTick() } {
            Ok(pts) => pts,
            Err(_) => return Ok(None),
        };

        // OnVideoStreamTick returns S_FALSE with pts == i64::MIN (or unchanged) when no new frame is due.
        if pts < 0 || self.last_pts == Some(pts) {
            return Ok(None);
        }

        let Some((w, h)) = self.native_size() else {
            return Ok(None);
        };

        self.ensure_surface_pool(w, h)?;
        let pool = self.pool.as_ref().expect("pool initialized above");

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
                .CopyResource(&pool.staging_texture, &pool.rt_texture);

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.d3d11_context
                .Map(&pool.staging_texture, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|err| RenderError::VideoPlayback(format!("D3D11 Map failed: {err}")))?;

            let row_bytes = (w as usize) * 4;
            let total_bytes = row_bytes * (h as usize);
            if self.frame_buffer.len() != total_bytes {
                self.frame_buffer.resize(total_bytes, 0);
            }

            let src_ptr = mapped.pData as *const u8;
            let src_pitch = mapped.RowPitch as usize;
            for row in 0..(h as usize) {
                let src_slice = std::slice::from_raw_parts(src_ptr.add(row * src_pitch), row_bytes);
                let dst_slice = &mut self.frame_buffer[row * row_bytes..(row + 1) * row_bytes];
                dst_slice.copy_from_slice(src_slice);
            }

            self.d3d11_context.Unmap(&pool.staging_texture, 0);
        }

        self.last_pts = Some(pts);
        Ok(Some((
            VideoFrameInfo {
                width: w,
                height: h,
                pts_100ns: pts,
            },
            &self.frame_buffer,
        )))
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
        let mut staging_texture = None;
        unsafe {
            self.d3d11_device
                .CreateTexture2D(&rt_desc, None, Some(&mut rt_texture))
                .map_err(|err| {
                    RenderError::VideoPlayback(format!("CreateTexture2D(RT) failed: {err}"))
                })?;
            self.d3d11_device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging_texture))
                .map_err(|err| {
                    RenderError::VideoPlayback(format!("CreateTexture2D(staging) failed: {err}"))
                })?;
        }

        self.pool = Some(FrameSurfacePool {
            width,
            height,
            rt_texture: rt_texture.expect("rt texture created"),
            staging_texture: staging_texture.expect("staging texture created"),
        });

        debug!(width, height, "allocated D3D11 video frame surface pool");
        Ok(())
    }
}

impl Drop for MfVideoPlayer {
    fn drop(&mut self) {
        let _ = unsafe { self.engine.Pause() };
        let _ = unsafe { self.engine.Shutdown() };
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

fn create_d3d11_video_device() -> Result<(ID3D11Device, ID3D11DeviceContext, bool), String> {
    let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;

    let mut device = None;
    let mut context = None;
    let hw_res = unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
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
    fn missing_video_returns_clean_error() {
        let res = MfVideoPlayer::open(r"C:\nonexistent\vesper_missing_video_12345.mp4", 0.0, true);
        assert!(matches!(res, Err(RenderError::VideoLoad { .. })));
    }
}
