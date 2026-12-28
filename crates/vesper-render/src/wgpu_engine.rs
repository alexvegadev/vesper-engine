use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use bytemuck::{Pod, Zeroable};
use raw_window_handle::RawWindowHandle;
use tracing::{debug, info, warn};
use vesper_protocol::{MonitorId, VideoFit, WallpaperSource};
use vesper_theme::{extract_dominant_accent_bgra_strided, extract_dominant_accent_rgba};
use wgpu::util::DeviceExt;

use crate::backend::{FrameMetrics, RenderBackend, SurfaceAttachSpec};
use crate::shaders::{
    DEFAULT_SHADER_ID, ReactiveFrameInput, ShaderUniforms, builtin_shaders, find_builtin_shader,
    full_wgsl_source,
};
use crate::video_mf::{
    MfVideoPlayer, PALETTE_SAMPLE_HEIGHT, PALETTE_SAMPLE_WIDTH, SharedD3d11VideoDevice,
};
use crate::webview::{WebView2Manager, normalize_web_wallpaper_url};
use crate::RenderError;
use windows_dx12::Win32::Foundation::HANDLE as Dx12Handle;
use windows_dx12::Win32::Graphics::Direct3D12::{ID3D12Fence, ID3D12Resource};

/// Information about the active `wgpu` GPU adapter.
#[derive(Debug, Clone)]
pub struct AdapterSummary {
    pub name: String,
    pub backend: String,
    pub device_type: String,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
struct VideoQuadUniforms {
    surface_size: [f32; 2],
    video_size: [f32; 2],
    /// 0 = Cover, 1 = Contain, 2 = Stretch
    fit_mode: u32,
    /// 1 = manual sRGB -> linear decode (for zero-copy DX12 `Bgra8Unorm` shared video textures)
    srgb_decode: u32,
    _pad: [u32; 2],
}

const VIDEO_QUAD_WGSL: &str = r#"
struct VideoUniforms {
    surface_size: vec2<f32>,
    video_size: vec2<f32>,
    fit_mode: u32,
    srgb_decode: u32,
    _pad1: u32,
    _pad2: u32,
};

@group(0) @binding(0)
var<uniform> vu: VideoUniforms;

@group(1) @binding(0)
var video_tex: texture_2d<f32>;

@group(1) @binding(1)
var video_sampler: sampler;

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOut {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>( 3.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    let p = pos[idx];
    var out: VertexOut;
    out.clip_position = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

fn srgb_to_linear_channel(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let surf_aspect = vu.surface_size.x / max(vu.surface_size.y, 1.0);
    let vid_aspect = vu.video_size.x / max(vu.video_size.y, 1.0);

    var uv = in.uv;
    if (vu.fit_mode == 0u) {
        // Cover: uniformly scale until both axes fill the screen, cropping overflow.
        if (surf_aspect > vid_aspect) {
            let scale = vid_aspect / surf_aspect;
            uv.y = (uv.y - 0.5) * scale + 0.5;
        } else {
            let scale = surf_aspect / vid_aspect;
            uv.x = (uv.x - 0.5) * scale + 0.5;
        }
    } else if (vu.fit_mode == 1u) {
        // Contain: preserve full frame with black bars where aspect ratios differ.
        if (surf_aspect > vid_aspect) {
            let scale = surf_aspect / vid_aspect;
            uv.x = (uv.x - 0.5) * scale + 0.5;
        } else {
            let scale = vid_aspect / surf_aspect;
            uv.y = (uv.y - 0.5) * scale + 0.5;
        }
        if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }
    }
    // fit_mode == 2u => Stretch (use raw uv directly)

    let sampled = textureSample(video_tex, video_sampler, uv);
    if (vu.srgb_decode != 0u) {
        return vec4<f32>(
            srgb_to_linear_channel(sampled.r),
            srgb_to_linear_channel(sampled.g),
            srgb_to_linear_channel(sampled.b),
            sampled.a
        );
    }
    return sampled;
}
"#;

/// Number of initial/dirty frames presented for static images so every swapchain flip-model
/// backbuffer is populated before entering zero-draw idle mode.
const STATIC_DIRTY_FRAMES: u8 = 3;

struct SharedVideoStream {
    player: MfVideoPlayer,
    width: u32,
    height: u32,
    texture: wgpu::Texture,
    texture_bind_group: wgpu::BindGroup,
    dx12_fence: Option<ID3D12Fence>,
    zero_copy_active: bool,
    has_frame: bool,
    frame_generation: u64,
}

struct SharedImageTexture {
    width: u32,
    height: u32,
    _texture: wgpu::Texture,
    texture_bind_group: wgpu::BindGroup,
    accent_rgb: [u8; 3],
}

struct ScaledShaderTarget {
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

struct MonitorSurface {
    monitor_id: MonitorId,
    hwnd_raw: isize,
    monitor_index: f32,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    shader_uniform_buffer: wgpu::Buffer,
    shader_bind_group: wgpu::BindGroup,
    video_uniform_buffer: wgpu::Buffer,
    video_uniform_bind_group: wgpu::BindGroup,
    last_video_uniforms: Option<VideoQuadUniforms>,
    scaled_shader_target: Option<ScaledShaderTarget>,
    active_shader_id: Option<&'static str>,
    dirty_frames: u8,
    last_video_generation: u64,
    source: WallpaperSource,
}

/// Multi-monitor `wgpu` composite renderer sharing a single DirectX 12 `Instance`, `Adapter`,
/// `Device`, `Queue`, shader pipeline cache, Media Foundation video decoder pool, and
/// Edge WebView2 STA manager across all displays.
pub struct WgpuShaderBackend {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    adapter_summary: AdapterSummary,
    device: wgpu::Device,
    queue: wgpu::Queue,
    shader_bind_group_layout: wgpu::BindGroupLayout,
    shader_pipeline_layout: wgpu::PipelineLayout,
    shader_pipelines: HashMap<(&'static str, wgpu::TextureFormat), wgpu::RenderPipeline>,
    video_uniform_bgl: wgpu::BindGroupLayout,
    video_texture_bgl: wgpu::BindGroupLayout,
    video_pipeline_layout: wgpu::PipelineLayout,
    video_sampler: wgpu::Sampler,
    video_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    d3d11_video_device: Option<SharedD3d11VideoDevice>,
    videos: HashMap<String, SharedVideoStream>,
    images: HashMap<String, SharedImageTexture>,
    webview: WebView2Manager,
    surfaces: Vec<MonitorSurface>,
    reactive_input: ReactiveFrameInput,
    latest_video_accent: Option<[u8; 3]>,
    last_palette_sample: Instant,
    shader_render_scale: f32,
    paused: bool,
    volume: f32,
    global_muted: bool,
}

impl WgpuShaderBackend {
    /// Initialize `wgpu` and attach surfaces for all supplied displays.
    ///
    /// # Safety
    /// Every `RawWindowHandle` inside `specs` must remain valid until [`Self::clear_surfaces`]
    /// is called or this backend is dropped.
    pub unsafe fn new(specs: &[SurfaceAttachSpec]) -> Result<Self, RenderError> {
        // Prefer native DirectX 12 on Windows (avoids third-party Vulkan overlay/capture hooks
        // such as OBS or game overlays hooking the desktop wallpaper), falling back to Vulkan.
        let mut instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            ..Default::default()
        });

        let mut raw_surfaces = unsafe { create_surfaces(&instance, specs)? };
        let adapter = match request_best_adapter(&instance, raw_surfaces.first().map(|(_, s)| s)) {
            Ok(adapter) => adapter,
            Err(_) => {
                warn!("no compatible DX12 adapter found; falling back to Vulkan");
                drop(raw_surfaces);
                instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
                    backends: wgpu::Backends::VULKAN,
                    ..Default::default()
                });
                raw_surfaces = unsafe { create_surfaces(&instance, specs)? };
                request_best_adapter(&instance, raw_surfaces.first().map(|(_, s)| s))?
            }
        };

        let info = adapter.get_info();
        let adapter_summary = AdapterSummary {
            name: info.name.clone(),
            backend: format!("{:?}", info.backend),
            device_type: format!("{:?}", info.device_type),
        };
        info!(
            adapter = %adapter_summary.name,
            backend = %adapter_summary.backend,
            device_type = %adapter_summary.device_type,
            "initialized wgpu adapter"
        );

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("vesper-wgpu-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults()
                    .using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
            },
            None,
        ))
        .map_err(|err| RenderError::DeviceCreation(err.to_string()))?;

        let shader_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("vesper-shader-uniform-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        let shader_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("vesper-shader-pipeline-layout"),
                bind_group_layouts: &[&shader_bind_group_layout],
                push_constant_ranges: &[],
            });

        let video_uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vesper-video-uniform-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let video_texture_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vesper-video-texture-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let video_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("vesper-video-pipeline-layout"),
                bind_group_layouts: &[&video_uniform_bgl, &video_texture_bgl],
                push_constant_ranges: &[],
            });

        let video_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("vesper-video-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let mut backend = Self {
            instance,
            adapter,
            adapter_summary,
            device,
            queue,
            shader_bind_group_layout,
            shader_pipeline_layout,
            shader_pipelines: HashMap::new(),
            video_uniform_bgl,
            video_texture_bgl,
            video_pipeline_layout,
            video_sampler,
            video_pipelines: HashMap::new(),
            d3d11_video_device: None,
            videos: HashMap::new(),
            images: HashMap::new(),
            webview: WebView2Manager::start(),
            surfaces: Vec::new(),
            reactive_input: ReactiveFrameInput::default(),
            latest_video_accent: None,
            last_palette_sample: Instant::now() - Duration::from_secs(10),
            shader_render_scale: 1.0,
            paused: false,
            volume: 0.5,
            global_muted: true,
        };

        for (idx, (spec, surface)) in raw_surfaces.into_iter().enumerate() {
            backend.configure_surface(idx, spec, surface)?;
        }

        Ok(backend)
    }

    /// Initialize a headless `wgpu` device with no surfaces (used in `FallbackStatic` mode or unit tests).
    pub fn new_headless() -> Result<Self, RenderError> {
        // SAFETY: empty slice contains no window handles.
        unsafe { Self::new(&[]) }
    }

    pub fn adapter_summary(&self) -> &AdapterSummary {
        &self.adapter_summary
    }

    pub fn surface_count(&self) -> usize {
        self.surfaces.len()
    }

    pub fn active_video_count(&self) -> usize {
        self.videos.len()
    }

    /// Whether any attached monitor renders an animated WGSL shader (needs cursor + FFT input).
    pub fn has_shader_surface(&self) -> bool {
        self.surfaces
            .iter()
            .any(|s| matches!(s.source, WallpaperSource::Shader { .. }))
    }

    /// Whether any attached monitor renders an unmuted audio-capable source (Video or Web).
    pub fn has_unmuted_audio_surface(&self) -> bool {
        self.surfaces.iter().any(|s| match &s.source {
            WallpaperSource::Video { muted, .. } | WallpaperSource::Web { muted, .. } => !*muted,
            WallpaperSource::Shader { .. } | WallpaperSource::Image { .. } => false,
        })
    }

    /// Whether the daemon loop needs continuous frame-rate pacing (`Shader`, `Video`, or pending
    /// dirty static `Image` draws). Returns `false` when all displays are settled static images
    /// or native WebView2 surfaces so the daemon idles with near-zero CPU/GPU load.
    pub fn needs_continuous_frame_pacing(&self) -> bool {
        self.surfaces.iter().any(|s| match &s.source {
            WallpaperSource::Shader { .. } => true,
            WallpaperSource::Video { path, .. } => {
                s.dirty_frames > 0 || self.videos.get(path).is_some_and(|v| !v.player.failed())
            }
            WallpaperSource::Image { .. } => s.dirty_frames > 0,
            WallpaperSource::Web { .. } => false,
        })
    }

    /// Configure internal render scale (`0.25..=1.0`) for WGSL procedural shaders.
    ///
    /// Values `< 1.0` render shaders to a smaller offscreen texture and linearly upscale to
    /// the swapchain, cutting fragment ALU & GPU power draw by `1 - scale^2` (e.g. `0.75` = 44%
    /// fewer pixels, `0.5` = 75% fewer pixels).
    pub fn set_shader_render_scale(&mut self, scale: f32) {
        let clamped = scale.clamp(0.25, 1.0);
        self.shader_render_scale = clamped;
        if clamped >= 0.999 {
            for ms in &mut self.surfaces {
                ms.scaled_shader_target = None;
            }
        } else {
            let formats: Vec<wgpu::TextureFormat> =
                self.surfaces.iter().map(|s| s.config.format).collect();
            for format in formats {
                self.ensure_video_pipeline(format);
            }
        }
    }

    pub fn shader_render_scale(&self) -> f32 {
        self.shader_render_scale
    }

    /// Update live audio FFT spectrum & cursor parallax inputs before rendering the next frame.
    pub fn set_reactive_input(&mut self, input: ReactiveFrameInput) {
        self.reactive_input = input;
    }

    /// Take the latest dominant RGB accent sampled from an active video wallpaper frame.
    pub fn take_video_accent(&mut self) -> Option<[u8; 3]> {
        self.latest_video_accent.take()
    }

    /// Drop all presentation surfaces. MUST be called before destroying the underlying Win32 HWNDs.
    pub fn clear_surfaces(&mut self) {
        self.webview.detach_all();
        self.surfaces.clear();
        self.videos.clear();
        self.images.clear();
    }

    /// Rebuild all surfaces from a new set of monitor HWNDs while reusing the existing GPU device & pipelines.
    ///
    /// # Safety
    /// Every `RawWindowHandle` inside `specs` must remain valid until [`Self::clear_surfaces`]
    /// is called or this backend is dropped.
    pub unsafe fn rebuild_surfaces(
        &mut self,
        specs: &[SurfaceAttachSpec],
    ) -> Result<(), RenderError> {
        self.webview.detach_all();
        self.surfaces.clear();
        for (idx, spec) in specs.iter().enumerate() {
            let target = wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: spec.raw_display_handle,
                raw_window_handle: spec.raw_window_handle,
            };
            let surface = unsafe { self.instance.create_surface_unsafe(target) }.map_err(|err| {
                RenderError::SurfaceCreation {
                    monitor_id: spec.monitor_id.to_string(),
                    reason: err.to_string(),
                }
            })?;
            self.configure_surface(idx, spec.clone(), surface)?;
        }
        self.prune_unused_videos();
        Ok(())
    }

    /// Assign a wallpaper source (WGSL shader, local video, or WebView2 HTML/WebGL) to a monitor.
    pub fn set_source(
        &mut self,
        monitor_id: Option<&MonitorId>,
        source: &WallpaperSource,
    ) -> Result<(), RenderError> {
        let formats: Vec<wgpu::TextureFormat> = self
            .surfaces
            .iter()
            .filter(|s| monitor_id.is_none_or(|id| &s.monitor_id == id))
            .map(|s| s.config.format)
            .collect();

        let resolved_shader_id = match source {
            WallpaperSource::Shader { id } => {
                let builtin = find_builtin_shader(id)
                    .ok_or_else(|| RenderError::UnknownShader(id.clone()))?;
                for format in formats {
                    self.ensure_shader_pipeline(builtin.id, format)?;
                }
                Some(builtin.id)
            }
            WallpaperSource::Video { path, muted, .. } => {
                for format in formats {
                    self.ensure_video_pipeline(format);
                }
                let effective_muted = self.global_muted || *muted;
                self.ensure_video_stream(path, effective_muted)?;
                None
            }
            WallpaperSource::Web { url, .. } => {
                let _ = normalize_web_wallpaper_url(url)?;
                None
            }
            WallpaperSource::Image { path, .. } => {
                for format in formats {
                    self.ensure_video_pipeline(format);
                }
                self.ensure_image_texture(path)?;
                None
            }
        };

        let paused = self.paused;
        for surface in &mut self.surfaces {
            if monitor_id.is_none_or(|id| &surface.monitor_id == id) {
                match source {
                    WallpaperSource::Web { url, muted } => {
                        let norm = normalize_web_wallpaper_url(url)?;
                        self.webview.attach(
                            surface.monitor_id.clone(),
                            surface.hwnd_raw,
                            surface.config.width,
                            surface.config.height,
                            norm,
                            *muted,
                            paused,
                        );
                    }
                    _ => {
                        if matches!(surface.source, WallpaperSource::Web { .. }) {
                            self.webview.detach(&surface.monitor_id);
                        }
                    }
                }
                surface.source = source.clone();
                surface.active_shader_id = resolved_shader_id;
                surface.dirty_frames = STATIC_DIRTY_FRAMES;
                surface.last_video_generation = 0;
                surface.last_video_uniforms = None;
            }
        }

        self.prune_unused_videos();
        Ok(())
    }

    /// Convenience helper for applying a shader by ID.
    pub fn set_shader(
        &mut self,
        monitor_id: Option<&MonitorId>,
        shader_id: &str,
    ) -> Result<(), RenderError> {
        self.set_source(
            monitor_id,
            &WallpaperSource::Shader {
                id: shader_id.to_string(),
            },
        )
    }

    /// Compile and validate all built-in WGSL shaders + the video quad pipeline (used in tests).
    pub fn validate_all_builtin_shaders(
        &mut self,
        format: wgpu::TextureFormat,
    ) -> Result<(), RenderError> {
        for shader in builtin_shaders() {
            self.ensure_shader_pipeline(shader.id, format)?;
        }
        self.ensure_video_pipeline(format);
        Ok(())
    }

    fn configure_surface(
        &mut self,
        idx: usize,
        spec: SurfaceAttachSpec,
        surface: wgpu::Surface<'static>,
    ) -> Result<(), RenderError> {
        let caps = surface.get_capabilities(&self.adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| RenderError::SurfaceCreation {
                monitor_id: spec.monitor_id.to_string(),
                reason: "surface reports no supported texture formats".into(),
            })?;

        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Fifo) {
            wgpu::PresentMode::Fifo
        } else {
            caps.present_modes
                .first()
                .copied()
                .unwrap_or(wgpu::PresentMode::Fifo)
        };

        let alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Opaque);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: spec.width.max(1),
            height: spec.height.max(1),
            present_mode,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&self.device, &config);

        let hwnd_raw = match spec.raw_window_handle {
            RawWindowHandle::Win32(h) => h.hwnd.get(),
            _ => 0,
        };

        // Prepare source pipeline (falling back to default shader if saved video/web file disappeared).
        let source = match &spec.source {
            WallpaperSource::Shader { id } if find_builtin_shader(id).is_some() => {
                self.ensure_shader_pipeline(id, format)?;
                spec.source.clone()
            }
            WallpaperSource::Video { path, muted, .. } => {
                self.ensure_video_pipeline(format);
                let effective_muted = self.global_muted || *muted;
                match self.ensure_video_stream(path, effective_muted) {
                    Ok(()) => spec.source.clone(),
                    Err(err) => {
                        warn!(
                            monitor = %spec.monitor_id,
                            path = %path,
                            error = %err,
                            "saved video wallpaper unavailable; falling back to default shader"
                        );
                        self.ensure_shader_pipeline(DEFAULT_SHADER_ID, format)?;
                        WallpaperSource::Shader {
                            id: DEFAULT_SHADER_ID.to_string(),
                        }
                    }
                }
            }
            WallpaperSource::Web { url, muted } => match normalize_web_wallpaper_url(url) {
                Ok(norm) => {
                    self.webview.attach(
                        spec.monitor_id.clone(),
                        hwnd_raw,
                        config.width,
                        config.height,
                        norm,
                        *muted,
                        self.paused,
                    );
                    spec.source.clone()
                }
                Err(err) => {
                    warn!(
                        monitor = %spec.monitor_id,
                        url = %url,
                        error = %err,
                        "saved web wallpaper unavailable; falling back to default shader"
                    );
                    self.ensure_shader_pipeline(DEFAULT_SHADER_ID, format)?;
                    WallpaperSource::Shader {
                        id: DEFAULT_SHADER_ID.to_string(),
                    }
                }
            },
            WallpaperSource::Image { path, .. } => {
                self.ensure_video_pipeline(format);
                match self.ensure_image_texture(path) {
                    Ok(()) => spec.source.clone(),
                    Err(err) => {
                        warn!(
                            monitor = %spec.monitor_id,
                            path = %path,
                            error = %err,
                            "saved image wallpaper unavailable; falling back to default shader"
                        );
                        self.ensure_shader_pipeline(DEFAULT_SHADER_ID, format)?;
                        WallpaperSource::Shader {
                            id: DEFAULT_SHADER_ID.to_string(),
                        }
                    }
                }
            }
            _ => {
                self.ensure_shader_pipeline(DEFAULT_SHADER_ID, format)?;
                WallpaperSource::Shader {
                    id: DEFAULT_SHADER_ID.to_string(),
                }
            }
        };

        let initial_shader_uniforms = ShaderUniforms {
            resolution: [config.width as f32, config.height as f32],
            time: 0.0,
            delta_time: 0.0,
            cursor: [0.5, 0.5],
            audio_level: 0.0,
            monitor_index: idx as f32,
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
            _pad: 0.0,
            bands: [[0.0; 4]; 4],
        };
        let shader_uniform_buffer =
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("vesper-shader-uniform-buffer"),
                    contents: bytemuck::bytes_of(&initial_shader_uniforms),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });
        let shader_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vesper-shader-uniform-bg"),
            layout: &self.shader_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: shader_uniform_buffer.as_entire_binding(),
            }],
        });

        let initial_video_uniforms = VideoQuadUniforms {
            surface_size: [config.width as f32, config.height as f32],
            video_size: [1920.0, 1080.0],
            fit_mode: 0,
            srgb_decode: 0,
            _pad: [0; 2],
        };
        let video_uniform_buffer =
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("vesper-video-uniform-buffer"),
                    contents: bytemuck::bytes_of(&initial_video_uniforms),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });
        let video_uniform_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vesper-video-uniform-bg"),
            layout: &self.video_uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: video_uniform_buffer.as_entire_binding(),
            }],
        });

        debug!(
            monitor = %spec.monitor_id,
            width = config.width,
            height = config.height,
            format = ?format,
            present_mode = ?present_mode,
            source = %source.label(),
            "configured wgpu monitor surface"
        );

        let active_shader_id = match &source {
            WallpaperSource::Shader { id } => find_builtin_shader(id).map(|b| b.id),
            _ => None,
        };

        self.surfaces.push(MonitorSurface {
            monitor_id: spec.monitor_id,
            hwnd_raw,
            monitor_index: idx as f32,
            surface,
            config,
            shader_uniform_buffer,
            shader_bind_group,
            video_uniform_buffer,
            video_uniform_bind_group,
            last_video_uniforms: None,
            scaled_shader_target: None,
            active_shader_id,
            dirty_frames: STATIC_DIRTY_FRAMES,
            last_video_generation: 0,
            source,
        });

        Ok(())
    }

    fn ensure_shader_pipeline(
        &mut self,
        shader_id: &str,
        format: wgpu::TextureFormat,
    ) -> Result<(), RenderError> {
        let builtin = find_builtin_shader(shader_id)
            .ok_or_else(|| RenderError::UnknownShader(shader_id.to_string()))?;
        let key = (builtin.id, format);
        if self.shader_pipelines.contains_key(&key) {
            return Ok(());
        }

        let wgsl = full_wgsl_source(&builtin);

        let module = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(builtin.id),
                source: wgpu::ShaderSource::Wgsl(wgsl.into()),
            });

        let pipeline = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(builtin.id),
                layout: Some(&self.shader_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });

        self.shader_pipelines.insert(key, pipeline);
        Ok(())
    }

    fn ensure_video_pipeline(&mut self, format: wgpu::TextureFormat) {
        if self.video_pipelines.contains_key(&format) {
            return;
        }

        let module = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("vesper-video-quad"),
                source: wgpu::ShaderSource::Wgsl(VIDEO_QUAD_WGSL.into()),
            });

        let pipeline = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("vesper-video-quad-pipeline"),
                layout: Some(&self.video_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });

        self.video_pipelines.insert(format, pipeline);
    }

    fn ensure_video_stream(&mut self, path: &str, muted: bool) -> Result<(), RenderError> {
        if let Some(stream) = self.videos.get_mut(path).filter(|s| !s.player.failed()) {
            stream.player.set_muted(muted);
            stream.player.set_volume(self.volume);
            if self.paused {
                stream.player.pause();
            } else {
                stream.player.resume();
            }
            return Ok(());
        }

        if self.d3d11_video_device.is_none() {
            let dx12_luid = query_dx12_adapter_luid(&self.device);
            match SharedD3d11VideoDevice::for_adapter_luid(dx12_luid) {
                Ok(dev) => self.d3d11_video_device = Some(dev),
                Err(err) => {
                    warn!(error = %err, "shared D3D11 video device init failed; player will create its own");
                }
            }
        }

        let mut player = MfVideoPlayer::open_with_device(
            path,
            self.volume,
            muted,
            self.d3d11_video_device.as_ref(),
        )?;
        if self.paused {
            player.pause();
        }
        // Catalog downloads include a poster next to assets/wallpaper.mp4. Keep it
        // visible until the first real frame, including during a codec conversion.
        let poster = player.path().with_file_name("preview.jpg");
        let preview = poster
            .parent()
            .filter(|dir| dir.ends_with("assets"))
            .and_then(|_| self.load_image_texture(&poster).ok());
        let has_frame = preview.is_some();
        let (texture, texture_bind_group) = if let Some(image) = preview {
            self.latest_video_accent = Some(image.accent_rgb);
            (image._texture, image.texture_bind_group)
        } else {
            create_textured_quad_resources(
                &self.device,
                &self.video_texture_bgl,
                &self.video_sampler,
                1,
                1,
                wgpu::TextureFormat::Bgra8UnormSrgb,
            )
        };

        self.videos.insert(
            path.to_string(),
            SharedVideoStream {
                player,
                width: texture.width(),
                height: texture.height(),
                texture,
                texture_bind_group,
                dx12_fence: None,
                zero_copy_active: false,
                has_frame,
                frame_generation: 0,
            },
        );
        Ok(())
    }

    fn ensure_image_texture(&mut self, path: &str) -> Result<(), RenderError> {
        if let Some(img) = self.images.get(path) {
            self.latest_video_accent = Some(img.accent_rgb);
            return Ok(());
        }

        let image = self.load_image_texture(Path::new(path))?;
        self.latest_video_accent = Some(image.accent_rgb);
        self.images.insert(path.to_string(), image);
        Ok(())
    }

    fn load_image_texture(&self, path: &Path) -> Result<SharedImageTexture, RenderError> {
        // Catalog thumbnails can be WebP even though the saved name ends in .jpg.
        let decoded = image::ImageReader::open(path)
            .and_then(|reader| reader.with_guessed_format())
            .map_err(image::ImageError::IoError)
            .and_then(|reader| reader.decode())
            .map_err(|err| RenderError::ImageLoad {
                path: path.display().to_string(),
                reason: err.to_string(),
            })?;
        let rgba = decoded.to_rgba8();
        let (width, height) = rgba.dimensions();
        let rgba_raw = rgba.into_raw();

        // Upload RGBA8 directly as Rgba8UnormSrgb — zero CPU channel swizzling.
        let accent_rgb = extract_dominant_accent_rgba(&rgba_raw, width, height);
        let (texture, texture_bind_group) = create_textured_quad_resources(
            &self.device,
            &self.video_texture_bgl,
            &self.video_sampler,
            width,
            height,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );

        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &rgba_raw,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        Ok(SharedImageTexture {
            width,
            height,
            _texture: texture,
            texture_bind_group,
            accent_rgb,
        })
    }

    fn prune_unused_videos(&mut self) {
        let active_video_paths: HashSet<String> = self
            .surfaces
            .iter()
            .filter_map(|s| match &s.source {
                WallpaperSource::Video { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect();
        self.videos.retain(|path, _| active_video_paths.contains(path));

        let active_image_paths: HashSet<String> = self
            .surfaces
            .iter()
            .filter_map(|s| match &s.source {
                WallpaperSource::Image { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect();
        self.images.retain(|path, _| active_image_paths.contains(path));
    }

    fn poll_video_streams(&mut self) -> usize {
        let mut decoded = 0usize;
        let device = &self.device;
        let queue = &self.queue;
        let bgl = &self.video_texture_bgl;
        let sampler = &self.video_sampler;
        let sample_palette = self.last_palette_sample.elapsed() >= Duration::from_millis(1500);
        let mut sampled_accent: Option<[u8; 3]> = None;

        let is_dx12 = self.adapter.get_info().backend == wgpu::Backend::Dx12;

        for (path, stream) in &mut self.videos {
            if stream.player.failed() {
                continue;
            }
            // Fast path: zero-copy D3D11VA -> DX12 shared NT-handle texture + GPU fence wait.
            if is_dx12 && stream.player.can_share_frames() {
                let want_palette = sample_palette && sampled_accent.is_none();
                match stream.player.poll_frame_zero_copy(want_palette, |pixels, row_pitch| {
                    sampled_accent = Some(extract_dominant_accent_bgra_strided(
                        pixels,
                        PALETTE_SAMPLE_WIDTH,
                        PALETTE_SAMPLE_HEIGHT,
                        row_pitch as usize,
                    ));
                }) {
                    Ok(Some(zc)) => {
                        let import_ok = if zc.handles_changed || !stream.zero_copy_active {
                            match import_dx12_shared_video(
                                device,
                                bgl,
                                sampler,
                                zc.info.width,
                                zc.info.height,
                                zc.texture_nt_handle,
                                zc.fence_nt_handle,
                            ) {
                                Ok((tex, bg, fence)) => {
                                    stream.texture = tex;
                                    stream.texture_bind_group = bg;
                                    stream.dx12_fence = Some(fence);
                                    stream.width = zc.info.width;
                                    stream.height = zc.info.height;
                                    stream.zero_copy_active = true;
                                    info!(
                                        path = %path,
                                        width = zc.info.width,
                                        height = zc.info.height,
                                        "activated zero-copy D3D11VA -> DX12 video texture interop"
                                    );
                                    true
                                }
                                Err(reason) => {
                                    warn!(
                                        path = %path,
                                        reason = %reason,
                                        "DX12 shared handle import failed; falling back to double-buffered staging"
                                    );
                                    stream.player.disable_zero_copy();
                                    stream.dx12_fence = None;
                                    stream.zero_copy_active = false;
                                    false
                                }
                            }
                        } else {
                            true
                        };

                        if import_ok {
                            if let Some(fence) = &stream.dx12_fence {
                                dx12_queue_wait_fence(device, fence, zc.fence_value);
                            }
                            stream.has_frame = true;
                            stream.frame_generation = stream.frame_generation.wrapping_add(1).max(1);
                            decoded += 1;
                            continue;
                        }
                    }
                    Ok(None) => continue,
                    Err(_) if stream.player.failed() => continue,
                    Err(err) => {
                        debug!(
                            path = %path,
                            error = %err,
                            "zero-copy video tick unavailable; using double-buffered staging fallback"
                        );
                        stream.player.disable_zero_copy();
                        stream.dx12_fence = None;
                        stream.zero_copy_active = false;
                    }
                }
            }

            // Fallback path: double-buffered D3D11 staging upload directly from mapped RowPitch.
            let mut stream_updated = false;
            let res = stream.player.poll_frame_mapped(|info, pixels, row_pitch| {
                if stream.width != info.width
                    || stream.height != info.height
                    || stream.texture.format() != wgpu::TextureFormat::Bgra8UnormSrgb
                {
                    let (tex, bg) = create_textured_quad_resources(
                        device,
                        bgl,
                        sampler,
                        info.width,
                        info.height,
                        wgpu::TextureFormat::Bgra8UnormSrgb,
                    );
                    stream.texture = tex;
                    stream.texture_bind_group = bg;
                    stream.width = info.width;
                    stream.height = info.height;
                }

                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &stream.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    pixels,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row_pitch),
                        rows_per_image: Some(info.height),
                    },
                    wgpu::Extent3d {
                        width: info.width,
                        height: info.height,
                        depth_or_array_layers: 1,
                    },
                );
                if sample_palette && sampled_accent.is_none() {
                    sampled_accent = Some(extract_dominant_accent_bgra_strided(
                        pixels,
                        info.width,
                        info.height,
                        row_pitch as usize,
                    ));
                }
                stream_updated = true;
            });

            match res {
                Ok(true) if stream_updated => {
                    stream.has_frame = true;
                    stream.frame_generation = stream.frame_generation.wrapping_add(1).max(1);
                    decoded += 1;
                }
                Ok(_) => {}
                Err(err) => {
                    warn!(path = %path, error = %err, "video playback error");
                }
            }
        }

        if let Some(rgb) = sampled_accent {
            self.latest_video_accent = Some(rgb);
            self.last_palette_sample = Instant::now();
        }

        decoded
    }
}

impl RenderBackend for WgpuShaderBackend {
    fn backend_name(&self) -> &'static str {
        let has_web = self
            .surfaces
            .iter()
            .any(|s| matches!(s.source, WallpaperSource::Web { .. }));
        if has_web && self.videos.is_empty() && self.images.is_empty() {
            "webview2"
        } else if !self.images.is_empty() && self.videos.is_empty() && !has_web {
            "wgpu-image"
        } else if has_web || !self.videos.is_empty() || !self.images.is_empty() {
            "wgpu-composite"
        } else {
            "wgpu-shader"
        }
    }

    fn pause(&mut self) {
        self.paused = true;
        for stream in self.videos.values_mut() {
            stream.player.pause();
        }
        self.webview.set_paused(true);
    }

    fn resume(&mut self) {
        self.paused = false;
        for stream in self.videos.values_mut() {
            stream.player.resume();
        }
        self.webview.set_paused(false);
    }

    fn is_paused(&self) -> bool {
        self.paused
    }

    fn resize(&mut self, monitor_id: &MonitorId, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        if let Some(ms) = self.surfaces.iter_mut().find(|s| &s.monitor_id == monitor_id) {
            if ms.config.width != width || ms.config.height != height {
                ms.config.width = width;
                ms.config.height = height;
                ms.surface.configure(&self.device, &ms.config);
                ms.dirty_frames = STATIC_DIRTY_FRAMES;
                ms.last_video_uniforms = None;
                if matches!(ms.source, WallpaperSource::Web { .. }) {
                    self.webview.resize(monitor_id, width, height);
                }
                debug!(monitor = %monitor_id, width, height, "reconfigured surface after resize");
            }
        }
    }

    fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        for stream in self.videos.values_mut() {
            stream.player.set_volume(self.volume);
        }
    }

    fn set_muted(&mut self, muted: bool) {
        self.global_muted = muted;
        self.webview.set_muted(muted);
        for surface in &self.surfaces {
            if let WallpaperSource::Video {
                path,
                muted: per_video_muted,
                ..
            } = &surface.source
            {
                if let Some(stream) = self.videos.get_mut(path) {
                    stream.player.set_muted(self.global_muted || *per_video_muted);
                }
            }
        }
    }

    fn render_frame(
        &mut self,
        elapsed_secs: f32,
        delta_secs: f32,
    ) -> Result<FrameMetrics, RenderError> {
        if self.paused {
            return Ok(FrameMetrics {
                surfaces_presented: 0,
                video_frames_decoded: 0,
                skipped_paused: true,
            });
        }

        let video_frames_decoded = self.poll_video_streams();
        // Keep the last good frame (or the catalog poster) on a decoder failure.
        // A standalone file may have neither, especially on daemon startup.
        let unavailable: Vec<_> = self
            .surfaces
            .iter()
            .filter_map(|surface| {
                let WallpaperSource::Video { path, .. } = &surface.source else {
                    return None;
                };
                let stream = self.videos.get(path)?;
                (stream.player.failed() && !stream.has_frame).then(|| surface.monitor_id.clone())
            })
            .collect();
        for monitor in unavailable {
            self.set_shader(Some(&monitor), DEFAULT_SHADER_ID)?;
        }
        let mut web_presented = 0usize;
        let reactive = self.reactive_input;
        let packed_bands = reactive.pack_bands();

        // Phase 1: Acquire swapchain textures ONLY for surfaces that actually need a redraw.
        let mut acquired: Vec<(usize, wgpu::SurfaceTexture)> =
            Vec::with_capacity(self.surfaces.len());

        for (idx, ms) in self.surfaces.iter_mut().enumerate() {
            let needs_draw = match &ms.source {
                WallpaperSource::Web { .. } => {
                    // Edge WebView2 renders natively via DirectComposition inside the HWND.
                    web_presented += 1;
                    false
                }
                WallpaperSource::Shader { .. } => true,
                WallpaperSource::Image { .. } => ms.dirty_frames > 0,
                WallpaperSource::Video { path, .. } => self.videos.get(path).is_some_and(|s| {
                    s.has_frame
                        && (ms.dirty_frames > 0 || s.frame_generation != ms.last_video_generation)
                }),
            };

            if !needs_draw {
                continue;
            }

            match ms.surface.get_current_texture() {
                Ok(frame) => acquired.push((idx, frame)),
                Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                    ms.surface.configure(&self.device, &ms.config);
                    ms.dirty_frames = STATIC_DIRTY_FRAMES;
                    ms.last_video_uniforms = None;
                }
                Err(wgpu::SurfaceError::Timeout) => {
                    warn!(monitor = %ms.monitor_id, "surface frame acquisition timed out");
                }
                Err(err) => {
                    return Err(RenderError::SurfaceAcquire {
                        monitor_id: ms.monitor_id.to_string(),
                        reason: err.to_string(),
                    });
                }
            }
        }

        if acquired.is_empty() {
            return Ok(FrameMetrics {
                surfaces_presented: web_presented,
                video_frames_decoded,
                skipped_paused: false,
            });
        }

        let use_scaled_shaders = self.shader_render_scale < 0.999;
        if use_scaled_shaders {
            let mut needed_formats = Vec::new();
            for (idx, _) in &acquired {
                let ms = &self.surfaces[*idx];
                if matches!(ms.source, WallpaperSource::Shader { .. }) {
                    needed_formats.push(ms.config.format);
                }
            }
            for fmt in needed_formats {
                self.ensure_video_pipeline(fmt);
            }
        }

        // Phase 2: Batch every dirty monitor's render pass into a SINGLE CommandEncoder & submit.
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vesper-frame-encoder"),
            });

        for (idx, frame) in &acquired {
            let ms = &mut self.surfaces[*idx];
            let view = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());

            match &ms.source {
                WallpaperSource::Shader { .. } => {
                    let (target_w, target_h) = if use_scaled_shaders {
                        let sw = ((ms.config.width as f32 * self.shader_render_scale).round() as u32)
                            .clamp(16, ms.config.width.max(16));
                        let sh = ((ms.config.height as f32 * self.shader_render_scale).round() as u32)
                            .clamp(16, ms.config.height.max(16));
                        let need_alloc = ms.scaled_shader_target.as_ref().is_none_or(|t| {
                            t.width != sw || t.height != sh || t.format != ms.config.format
                        });
                        if need_alloc {
                            ms.scaled_shader_target = Some(create_scaled_shader_target(
                                &self.device,
                                &self.video_texture_bgl,
                                &self.video_sampler,
                                sw,
                                sh,
                                ms.config.format,
                            ));
                        }
                        (sw, sh)
                    } else {
                        ms.scaled_shader_target = None;
                        (ms.config.width, ms.config.height)
                    };

                    let uniforms = ShaderUniforms {
                        resolution: [target_w as f32, target_h as f32],
                        time: elapsed_secs,
                        delta_time: delta_secs,
                        cursor: reactive.cursor_norm,
                        audio_level: reactive.audio_level,
                        monitor_index: ms.monitor_index,
                        bass: reactive.bass,
                        mid: reactive.mid,
                        treble: reactive.treble,
                        _pad: 0.0,
                        bands: packed_bands,
                    };
                    self.queue
                        .write_buffer(&ms.shader_uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

                    if let Some(shader_id) = ms.active_shader_id {
                        if let Some(pipeline) =
                            self.shader_pipelines.get(&(shader_id, ms.config.format))
                        {
                            if let Some(scaled) = &ms.scaled_shader_target {
                                // Pass 1: shade at reduced internal resolution
                                {
                                    let mut pass =
                                        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                            label: Some("vesper-shader-scaled-pass"),
                                            color_attachments: &[Some(
                                                wgpu::RenderPassColorAttachment {
                                                    view: &scaled.view,
                                                    resolve_target: None,
                                                    ops: wgpu::Operations {
                                                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                                        store: wgpu::StoreOp::Store,
                                                    },
                                                },
                                            )],
                                            depth_stencil_attachment: None,
                                            timestamp_writes: None,
                                            occlusion_query_set: None,
                                        });
                                    pass.set_pipeline(pipeline);
                                    pass.set_bind_group(0, &ms.shader_bind_group, &[]);
                                    pass.draw(0..3, 0..1);
                                }
                                // Pass 2: linear upscale onto full swapchain
                                if let Some(upscale_pipe) =
                                    self.video_pipelines.get(&ms.config.format)
                                {
                                    let upscale_uniforms = VideoQuadUniforms {
                                        surface_size: [
                                            ms.config.width as f32,
                                            ms.config.height as f32,
                                        ],
                                        video_size: [scaled.width as f32, scaled.height as f32],
                                        fit_mode: 2, // Stretch 1:1
                                        srgb_decode: 0,
                                        _pad: [0; 2],
                                    };
                                    if ms.last_video_uniforms != Some(upscale_uniforms) {
                                        self.queue.write_buffer(
                                            &ms.video_uniform_buffer,
                                            0,
                                            bytemuck::bytes_of(&upscale_uniforms),
                                        );
                                        ms.last_video_uniforms = Some(upscale_uniforms);
                                    }
                                    let mut pass =
                                        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                            label: Some("vesper-shader-upscale-pass"),
                                            color_attachments: &[Some(
                                                wgpu::RenderPassColorAttachment {
                                                    view: &view,
                                                    resolve_target: None,
                                                    ops: wgpu::Operations {
                                                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                                        store: wgpu::StoreOp::Store,
                                                    },
                                                },
                                            )],
                                            depth_stencil_attachment: None,
                                            timestamp_writes: None,
                                            occlusion_query_set: None,
                                        });
                                    pass.set_pipeline(upscale_pipe);
                                    pass.set_bind_group(0, &ms.video_uniform_bind_group, &[]);
                                    pass.set_bind_group(1, &scaled.bind_group, &[]);
                                    pass.draw(0..3, 0..1);
                                }
                            } else {
                                let mut pass =
                                    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                        label: Some("vesper-shader-pass"),
                                        color_attachments: &[Some(
                                            wgpu::RenderPassColorAttachment {
                                                view: &view,
                                                resolve_target: None,
                                                ops: wgpu::Operations {
                                                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                                    store: wgpu::StoreOp::Store,
                                                },
                                            },
                                        )],
                                        depth_stencil_attachment: None,
                                        timestamp_writes: None,
                                        occlusion_query_set: None,
                                    });
                                pass.set_pipeline(pipeline);
                                pass.set_bind_group(0, &ms.shader_bind_group, &[]);
                                pass.draw(0..3, 0..1);
                            }
                        }
                    }
                }
                WallpaperSource::Video { path, fit, .. } => {
                    if let (Some(pipeline), Some(stream)) = (
                        self.video_pipelines.get(&ms.config.format),
                        self.videos.get(path),
                    ) {
                        let fit_mode = match fit {
                            VideoFit::Cover => 0,
                            VideoFit::Contain => 1,
                            VideoFit::Stretch => 2,
                        };
                        let uniforms = VideoQuadUniforms {
                            surface_size: [ms.config.width as f32, ms.config.height as f32],
                            video_size: [stream.width as f32, stream.height as f32],
                            fit_mode,
                            srgb_decode: u32::from(stream.zero_copy_active),
                            _pad: [0; 2],
                        };
                        if ms.last_video_uniforms != Some(uniforms) {
                            self.queue.write_buffer(
                                &ms.video_uniform_buffer,
                                0,
                                bytemuck::bytes_of(&uniforms),
                            );
                            ms.last_video_uniforms = Some(uniforms);
                        }

                        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("vesper-video-pass"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &view,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: None,
                            timestamp_writes: None,
                            occlusion_query_set: None,
                        });
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(0, &ms.video_uniform_bind_group, &[]);
                        pass.set_bind_group(1, &stream.texture_bind_group, &[]);
                        pass.draw(0..3, 0..1);

                        ms.last_video_generation = stream.frame_generation;
                        ms.dirty_frames = ms.dirty_frames.saturating_sub(1);
                    }
                }
                WallpaperSource::Image { path, fit } => {
                    if let (Some(pipeline), Some(img)) = (
                        self.video_pipelines.get(&ms.config.format),
                        self.images.get(path),
                    ) {
                        let fit_mode = match fit {
                            VideoFit::Cover => 0,
                            VideoFit::Contain => 1,
                            VideoFit::Stretch => 2,
                        };
                        let uniforms = VideoQuadUniforms {
                            surface_size: [ms.config.width as f32, ms.config.height as f32],
                            video_size: [img.width as f32, img.height as f32],
                            fit_mode,
                            srgb_decode: 0,
                            _pad: [0; 2],
                        };
                        if ms.last_video_uniforms != Some(uniforms) {
                            self.queue.write_buffer(
                                &ms.video_uniform_buffer,
                                0,
                                bytemuck::bytes_of(&uniforms),
                            );
                            ms.last_video_uniforms = Some(uniforms);
                        }

                        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("vesper-image-pass"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &view,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: None,
                            timestamp_writes: None,
                            occlusion_query_set: None,
                        });
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(0, &ms.video_uniform_bind_group, &[]);
                        pass.set_bind_group(1, &img.texture_bind_group, &[]);
                        pass.draw(0..3, 0..1);

                        ms.dirty_frames = ms.dirty_frames.saturating_sub(1);
                    }
                }
                WallpaperSource::Web { .. } => {}
            }
        }

        self.queue.submit(std::iter::once(encoder.finish()));

        // Phase 3: Present all acquired swapchains after the batched GPU submission.
        let drawn = acquired.len();
        for (_, frame) in acquired {
            frame.present();
        }

        Ok(FrameMetrics {
            surfaces_presented: drawn + web_presented,
            video_frames_decoded,
            skipped_paused: false,
        })
    }
}

fn query_dx12_adapter_luid(device: &wgpu::Device) -> Option<(u32, i32)> {
    unsafe {
        device.as_hal::<wgpu::hal::api::Dx12, _, _>(|hal_dev| {
            hal_dev.map(|d| {
                let luid = d.raw_device().GetAdapterLuid();
                (luid.LowPart, luid.HighPart)
            })
        })
    }
}

fn import_dx12_shared_video(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
    texture_nt_handle: isize,
    fence_nt_handle: isize,
) -> Result<(wgpu::Texture, wgpu::BindGroup, ID3D12Fence), String> {
    let extent = wgpu::Extent3d {
        width: width.max(1),
        height: height.max(1),
        depth_or_array_layers: 1,
    };
    let (hal_tex, dx12_fence) = unsafe {
        device.as_hal::<wgpu::hal::api::Dx12, _, _>(|hal_dev| {
            let Some(dev) = hal_dev else {
                return Err("wgpu device is not running on DX12".to_string());
            };
            let raw_dev = dev.raw_device();

            let mut res_opt: Option<ID3D12Resource> = None;
            raw_dev
                .OpenSharedHandle(Dx12Handle(texture_nt_handle as *mut _), &mut res_opt)
                .map_err(|e| format!("ID3D12Device::OpenSharedHandle(texture) failed: {e}"))?;
            let resource = res_opt.ok_or("OpenSharedHandle(texture) returned null")?;

            let mut fence_opt: Option<ID3D12Fence> = None;
            raw_dev
                .OpenSharedHandle(Dx12Handle(fence_nt_handle as *mut _), &mut fence_opt)
                .map_err(|e| format!("ID3D12Device::OpenSharedHandle(fence) failed: {e}"))?;
            let fence = fence_opt.ok_or("OpenSharedHandle(fence) returned null")?;

            let hal_tex = wgpu::hal::dx12::Device::texture_from_raw(
                resource,
                wgpu::TextureFormat::Bgra8Unorm,
                wgpu::TextureDimension::D2,
                extent,
                1,
                1,
            );
            Ok((hal_tex, fence))
        })
    }?;

    let desc = wgpu::TextureDescriptor {
        label: Some("vesper-video-shared-dx12"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    };
    let texture = unsafe { device.create_texture_from_hal::<wgpu::hal::api::Dx12>(hal_tex, &desc) };
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("vesper-video-shared-dx12-bg"),
        layout: bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });

    Ok((texture, bind_group, dx12_fence))
}

fn dx12_queue_wait_fence(device: &wgpu::Device, fence: &ID3D12Fence, value: u64) {
    unsafe {
        device.as_hal::<wgpu::hal::api::Dx12, _, _>(|hal_dev| {
            if let Some(dev) = hal_dev {
                let _ = dev.raw_queue().Wait(fence, value);
            }
        });
    }
}

fn create_scaled_shader_target(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> ScaledShaderTarget {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("vesper-scaled-shader-target"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("vesper-scaled-shader-bg"),
        layout: bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    ScaledShaderTarget {
        width,
        height,
        format,
        _texture: texture,
        view,
        bind_group,
    }
}

fn create_textured_quad_resources(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::BindGroup) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("vesper-quad-texture"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });

    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("vesper-video-texture-bg"),
        layout: bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });

    (texture, bind_group)
}

unsafe fn create_surfaces(
    instance: &wgpu::Instance,
    specs: &[SurfaceAttachSpec],
) -> Result<Vec<(SurfaceAttachSpec, wgpu::Surface<'static>)>, RenderError> {
    let mut raw_surfaces = Vec::with_capacity(specs.len());
    for spec in specs {
        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: spec.raw_display_handle,
            raw_window_handle: spec.raw_window_handle,
        };
        let surface = unsafe { instance.create_surface_unsafe(target) }.map_err(|err| {
            RenderError::SurfaceCreation {
                monitor_id: spec.monitor_id.to_string(),
                reason: err.to_string(),
            }
        })?;
        raw_surfaces.push((spec.clone(), surface));
    }
    Ok(raw_surfaces)
}

fn request_best_adapter(
    instance: &wgpu::Instance,
    compatible_surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter, RenderError> {
    let attempts = [
        (wgpu::PowerPreference::LowPower, false),
        (wgpu::PowerPreference::HighPerformance, false),
        (wgpu::PowerPreference::None, true),
    ];

    for (power_preference, force_fallback_adapter) in attempts {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference,
            compatible_surface,
            force_fallback_adapter,
        }));
        if let Some(adapter) = adapter {
            return Ok(adapter);
        }
    }

    Err(RenderError::NoAdapter)
}

#[cfg(test)]
mod video_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_device_compiles_all_builtin_wgsl_and_video_shaders() {
        let mut backend = WgpuShaderBackend::new_headless()
            .expect("should obtain DX12/Vulkan or software fallback adapter");
        backend
            .validate_all_builtin_shaders(wgpu::TextureFormat::Bgra8UnormSrgb)
            .expect("all built-in WGSL and video quad shaders must compile cleanly");
    }

    #[test]
    fn pause_skips_frame_presentation() {
        let mut backend = WgpuShaderBackend::new_headless().expect("headless backend");
        backend.pause();
        assert!(backend.is_paused());
        let metrics = backend.render_frame(1.0, 0.016).expect("render paused");
        assert!(metrics.skipped_paused);
        assert_eq!(metrics.surfaces_presented, 0);
    }

    #[test]
    fn video_uniform_buffer_is_16_byte_aligned() {
        assert_eq!(std::mem::size_of::<VideoQuadUniforms>() % 16, 0);
        assert_eq!(std::mem::size_of::<VideoQuadUniforms>(), 32);
    }
}
