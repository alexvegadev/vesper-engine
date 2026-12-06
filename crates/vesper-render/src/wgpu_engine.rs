use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use bytemuck::{Pod, Zeroable};
use raw_window_handle::RawWindowHandle;
use tracing::{debug, info, warn};
use vesper_protocol::{MonitorId, VideoFit, WallpaperSource};
use vesper_theme::extract_dominant_accent_bgra;
use wgpu::util::DeviceExt;

use crate::backend::{FrameMetrics, RenderBackend, SurfaceAttachSpec};
use crate::shaders::{
    DEFAULT_SHADER_ID, ReactiveFrameInput, ShaderUniforms, builtin_shaders, find_builtin_shader,
    full_wgsl_source,
};
use crate::video_mf::MfVideoPlayer;
use crate::webview::{WebView2Manager, normalize_web_wallpaper_url};
use crate::RenderError;

/// Information about the active `wgpu` GPU adapter.
#[derive(Debug, Clone)]
pub struct AdapterSummary {
    pub name: String,
    pub backend: String,
    pub device_type: String,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct VideoQuadUniforms {
    surface_size: [f32; 2],
    video_size: [f32; 2],
    /// 0 = Cover, 1 = Contain, 2 = Stretch
    fit_mode: u32,
    _pad: [u32; 3],
}

const VIDEO_QUAD_WGSL: &str = r#"
struct VideoUniforms {
    surface_size: vec2<f32>,
    video_size: vec2<f32>,
    fit_mode: u32,
    _pad0: u32,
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

    return textureSample(video_tex, video_sampler, uv);
}
"#;

struct SharedVideoStream {
    player: MfVideoPlayer,
    width: u32,
    height: u32,
    texture: wgpu::Texture,
    texture_bind_group: wgpu::BindGroup,
    has_frame: bool,
}

struct SharedImageTexture {
    width: u32,
    height: u32,
    _texture: wgpu::Texture,
    texture_bind_group: wgpu::BindGroup,
    accent_rgb: [u8; 3],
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
    shader_pipelines: HashMap<(String, wgpu::TextureFormat), wgpu::RenderPipeline>,
    video_uniform_bgl: wgpu::BindGroupLayout,
    video_texture_bgl: wgpu::BindGroupLayout,
    video_pipeline_layout: wgpu::PipelineLayout,
    video_sampler: wgpu::Sampler,
    video_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    videos: HashMap<String, SharedVideoStream>,
    images: HashMap<String, SharedImageTexture>,
    webview: WebView2Manager,
    surfaces: Vec<MonitorSurface>,
    reactive_input: ReactiveFrameInput,
    latest_video_accent: Option<[u8; 3]>,
    last_palette_sample: Instant,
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
            videos: HashMap::new(),
            images: HashMap::new(),
            webview: WebView2Manager::start(),
            surfaces: Vec::new(),
            reactive_input: ReactiveFrameInput::default(),
            latest_video_accent: None,
            last_palette_sample: Instant::now() - Duration::from_secs(10),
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

        match source {
            WallpaperSource::Shader { id } => {
                if find_builtin_shader(id).is_none() {
                    return Err(RenderError::UnknownShader(id.clone()));
                }
                for format in formats {
                    self.ensure_shader_pipeline(id, format)?;
                }
            }
            WallpaperSource::Video { path, muted, .. } => {
                for format in formats {
                    self.ensure_video_pipeline(format);
                }
                let effective_muted = self.global_muted || *muted;
                self.ensure_video_stream(path, effective_muted)?;
            }
            WallpaperSource::Web { url, .. } => {
                let _ = normalize_web_wallpaper_url(url)?;
            }
            WallpaperSource::Image { path, .. } => {
                for format in formats {
                    self.ensure_video_pipeline(format);
                }
                self.ensure_image_texture(path)?;
            }
        }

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
            _pad: [0; 3],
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
            source,
        });

        Ok(())
    }

    fn ensure_shader_pipeline(
        &mut self,
        shader_id: &str,
        format: wgpu::TextureFormat,
    ) -> Result<(), RenderError> {
        let key = (shader_id.to_string(), format);
        if self.shader_pipelines.contains_key(&key) {
            return Ok(());
        }

        let builtin = find_builtin_shader(shader_id)
            .ok_or_else(|| RenderError::UnknownShader(shader_id.to_string()))?;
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
        if let Some(stream) = self.videos.get_mut(path) {
            stream.player.set_muted(muted);
            stream.player.set_volume(self.volume);
            if self.paused {
                stream.player.pause();
            } else {
                stream.player.resume();
            }
            return Ok(());
        }

        let mut player = MfVideoPlayer::open(path, self.volume, muted)?;
        if self.paused {
            player.pause();
        }
        let (texture, texture_bind_group) = create_video_texture_resources(
            &self.device,
            &self.video_texture_bgl,
            &self.video_sampler,
            1,
            1,
        );

        self.videos.insert(
            path.to_string(),
            SharedVideoStream {
                player,
                width: 1,
                height: 1,
                texture,
                texture_bind_group,
                has_frame: false,
            },
        );
        Ok(())
    }

    fn ensure_image_texture(&mut self, path: &str) -> Result<(), RenderError> {
        if let Some(img) = self.images.get(path) {
            self.latest_video_accent = Some(img.accent_rgb);
            return Ok(());
        }

        let decoded = image::open(path).map_err(|err| RenderError::ImageLoad {
            path: path.to_string(),
            reason: err.to_string(),
        })?;
        let rgba = decoded.to_rgba8();
        let (width, height) = rgba.dimensions();

        // Convert RGBA -> BGRA so we reuse our existing Bgra8UnormSrgb textured quad pipeline.
        let mut bgra = rgba.into_raw();
        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2);
        }

        let accent_rgb = extract_dominant_accent_bgra(&bgra, width, height);
        let (texture, texture_bind_group) = create_video_texture_resources(
            &self.device,
            &self.video_texture_bgl,
            &self.video_sampler,
            width,
            height,
        );

        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bgra,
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

        self.latest_video_accent = Some(accent_rgb);
        self.images.insert(
            path.to_string(),
            SharedImageTexture {
                width,
                height,
                _texture: texture,
                texture_bind_group,
                accent_rgb,
            },
        );
        Ok(())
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

        for (path, stream) in &mut self.videos {
            match stream.player.poll_frame() {
                Ok(Some((info, pixels))) => {
                    if stream.width != info.width || stream.height != info.height {
                        let (tex, bg) = create_video_texture_resources(
                            device,
                            bgl,
                            sampler,
                            info.width,
                            info.height,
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
                            bytes_per_row: Some(info.width * 4),
                            rows_per_image: Some(info.height),
                        },
                        wgpu::Extent3d {
                            width: info.width,
                            height: info.height,
                            depth_or_array_layers: 1,
                        },
                    );
                    if sample_palette && sampled_accent.is_none() {
                        sampled_accent =
                            Some(extract_dominant_accent_bgra(pixels, info.width, info.height));
                    }
                    stream.has_frame = true;
                    decoded += 1;
                }
                Ok(None) => {}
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
        let mut presented = 0usize;
        let reactive = self.reactive_input;
        let packed_bands = reactive.pack_bands();

        for ms in &mut self.surfaces {
            // Monitors showing Edge WebView2 render natively via DirectComposition inside the HWND.
            if matches!(ms.source, WallpaperSource::Web { .. }) {
                presented += 1;
                continue;
            }

            let frame = match ms.surface.get_current_texture() {
                Ok(frame) => frame,
                Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                    ms.surface.configure(&self.device, &ms.config);
                    continue;
                }
                Err(wgpu::SurfaceError::Timeout) => {
                    warn!(monitor = %ms.monitor_id, "surface frame acquisition timed out");
                    continue;
                }
                Err(err) => {
                    return Err(RenderError::SurfaceAcquire {
                        monitor_id: ms.monitor_id.to_string(),
                        reason: err.to_string(),
                    });
                }
            };

            let view = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());

            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("vesper-frame-encoder"),
                });

            match &ms.source {
                WallpaperSource::Shader { id } => {
                    let uniforms = ShaderUniforms {
                        resolution: [ms.config.width as f32, ms.config.height as f32],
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

                    if let Some(pipeline) = self.shader_pipelines.get(&(id.clone(), ms.config.format))
                    {
                        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("vesper-shader-pass"),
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
                        pass.set_bind_group(0, &ms.shader_bind_group, &[]);
                        pass.draw(0..3, 0..1);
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
                            _pad: [0; 3],
                        };
                        self.queue.write_buffer(
                            &ms.video_uniform_buffer,
                            0,
                            bytemuck::bytes_of(&uniforms),
                        );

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
                            _pad: [0; 3],
                        };
                        self.queue.write_buffer(
                            &ms.video_uniform_buffer,
                            0,
                            bytemuck::bytes_of(&uniforms),
                        );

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
                    }
                }
                WallpaperSource::Web { .. } => {}
            }

            self.queue.submit(std::iter::once(encoder.finish()));
            frame.present();
            presented += 1;
        }

        Ok(FrameMetrics {
            surfaces_presented: presented,
            video_frames_decoded,
            skipped_paused: false,
        })
    }
}

fn create_video_texture_resources(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::BindGroup) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("vesper-video-frame-texture"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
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
