mod ipc_server;
mod state;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::Parser;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;
use vesper_host::{DesktopHost, HostEvent, WindowedConfig, current_os_version_string};
use vesper_protocol::{
    DEFAULT_PIPE_NAME, HostMode, Request, Response, ResponseEnvelope, VideoFit, WallpaperSource,
    pipe_path,
};
use vesper_render::{
    RenderBackend, SurfaceAttachSpec, WgpuShaderBackend, builtin_shaders, find_builtin_shader,
};
use vesper_watcher::Win32Watcher;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::HSTRING;

use crate::ipc_server::{IpcCommand, start_ipc_server};
use crate::state::{DaemonState, PersistentConfig};

#[derive(Debug, Parser)]
#[command(
    name = "vesper-daemon",
    version,
    about = "Vesper Engine live wallpaper background daemon"
)]
struct CliArgs {
    /// Run in a standalone preview window instead of attaching behind desktop icons.
    #[arg(long)]
    windowed: bool,

    /// Preview window width when `--windowed` is enabled.
    #[arg(long, default_value_t = 1280)]
    width: u32,

    /// Preview window height when `--windowed` is enabled.
    #[arg(long, default_value_t = 720)]
    height: u32,

    /// Override initial shader preset (e.g. vesper-aurora, vesper-waves, vesper-dusk).
    #[arg(long)]
    shader: Option<String>,

    /// Start immediately with a local video wallpaper file (MP4, WebM, MKV, MOV).
    #[arg(long)]
    video: Option<String>,

    /// Override target frame rate (1–240 FPS).
    #[arg(long)]
    fps: Option<u32>,

    /// Override Named Pipe name (defaults to `vesper-engine-v1`).
    #[arg(long, default_value = DEFAULT_PIPE_NAME)]
    pipe: String,

    /// Do not load or write `%APPDATA%\vesper-engine\config.toml`.
    #[arg(long)]
    no_config: bool,

    /// Disable automatic fullscreen/battery/lock pausing (useful for automated tests).
    #[arg(long)]
    no_watcher: bool,
}

/// RAII guard for the per-pipe Windows named mutex preventing duplicate daemon instances.
struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    fn acquire(pipe_name: &str) -> Result<Self> {
        let sanitized: String = pipe_name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let mutex_name = HSTRING::from(format!(r"Local\VesperEngineDaemon_{sanitized}"));

        let handle =
            unsafe { CreateMutexW(None, false, &mutex_name) }.context("CreateMutexW failed")?;

        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            let _ = unsafe { CloseHandle(handle) };
            anyhow::bail!(
                "another vesper-daemon instance is already running for pipe '{pipe_name}'"
            );
        }

        Ok(Self { handle })
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

fn build_surface_specs(host: &DesktopHost, state: &DaemonState) -> Result<Vec<SurfaceAttachSpec>> {
    let mut specs = Vec::with_capacity(host.windows().len());
    for win in host.windows() {
        let (width, height) = win.size();
        let source = state
            .assignments
            .get(win.monitor_id())
            .cloned()
            .unwrap_or_else(|| state.config.default_source.clone());
        let raw_display_handle = win.display_handle()?.as_raw();
        let raw_window_handle = win.window_handle()?.as_raw();
        specs.push(SurfaceAttachSpec {
            monitor_id: win.monitor_id().clone(),
            raw_display_handle,
            raw_window_handle,
            width,
            height,
            source,
        });
    }
    Ok(specs)
}

fn install_ctrlc_handler(stop_flag: Arc<AtomicBool>) {
    std::thread::Builder::new()
        .name("vesper-ctrlc-watcher".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    info!("received Ctrl+C; initiating clean shutdown");
                    stop_flag.store(true, Ordering::SeqCst);
                }
            });
        })
        .ok();
}

fn sync_renderer_pause(state: &DaemonState, renderer: &mut WgpuShaderBackend) {
    if state.is_paused() && !renderer.is_paused() {
        info!(reasons = %format_reasons(&state.pause_reasons), "pausing renderer");
        renderer.pause();
    } else if !state.is_paused() && renderer.is_paused() {
        info!("resuming renderer");
        renderer.resume();
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,wgpu_core=warn,wgpu_hal=warn,naga=warn")),
        )
        .init();

    let args = CliArgs::parse();
    let _instance_guard = SingleInstanceGuard::acquire(&args.pipe)?;

    let mut config = if args.no_config {
        PersistentConfig::default()
    } else {
        PersistentConfig::load()
    };

    if let Some(fps) = args.fps {
        config.target_fps = fps.clamp(1, 240);
    }
    if args.no_watcher {
        config.watcher_policy.pause_on_fullscreen = false;
        config.watcher_policy.pause_on_session_lock = false;
        config.watcher_policy.battery_policy = vesper_protocol::BatteryPolicy::Ignore;
    }
    if let Some(shader) = &args.shader {
        if find_builtin_shader(shader).is_none() {
            anyhow::bail!(
                "unknown shader '{shader}'. Available: {}",
                builtin_shaders()
                    .iter()
                    .map(|s| s.id)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        config.default_source = WallpaperSource::Shader { id: shader.clone() };
        config.monitor_sources.clear();
    }
    if let Some(video_path) = &args.video {
        if !std::path::Path::new(video_path).exists() {
            anyhow::bail!("video file does not exist: '{video_path}'");
        }
        config.default_source = WallpaperSource::Video {
            path: video_path.clone(),
            fit: VideoFit::Cover,
            muted: config.muted,
        };
        config.monitor_sources.clear();
    }

    let os_version = current_os_version_string();
    info!(os = %os_version, windowed = args.windowed, "starting vesper-daemon");

    // 1. Initialize Win32 Desktop Host on the main thread (owns Win32 message loop & HWNDs).
    let mut host = if args.windowed {
        DesktopHost::new_windowed(WindowedConfig {
            width: args.width,
            height: args.height,
        })
        .context("failed to initialize windowed preview host")?
    } else {
        let (host, report) =
            DesktopHost::new_desktop().context("failed to initialize Win32 desktop host")?;
        if let Some(r) = report {
            info!(
                topology = %r.topology,
                monitors = host.monitors().len(),
                "desktop shell topology validated"
            );
        }
        host
    };

    // 2. Initialize authoritative DaemonState and Win32Watcher.
    let watcher_policy = config.watcher_policy.clone();
    let mut state = DaemonState::new(
        os_version,
        host.mode(),
        host.topology(),
        String::new(),
        String::new(),
        host.monitors().to_vec(),
        config,
        !args.no_config,
    );
    let mut watcher = Win32Watcher::new(watcher_policy, state.target_fps);

    // 3. Initialize shared multi-monitor wgpu + Media Foundation renderer.
    let specs = build_surface_specs(&host, &state)?;
    let mut renderer = if specs.is_empty() {
        WgpuShaderBackend::new_headless().context("failed to initialize headless wgpu backend")?
    } else {
        // SAFETY: `renderer.clear_surfaces()` is explicitly called before `host` drops or rebuilds HWNDs.
        unsafe { WgpuShaderBackend::new(&specs) }
            .context("failed to initialize wgpu composite backend")?
    };
    renderer.set_volume(state.volume);
    renderer.set_muted(state.muted);

    // Apply initial watcher evaluation immediately.
    let initial_decision = watcher.evaluate_now(state.target_fps);
    state.apply_watcher_decision(&initial_decision);
    sync_renderer_pause(&state, &mut renderer);

    let adapter = renderer.adapter_summary().clone();
    state.gpu_adapter = adapter.name;
    state.gpu_backend = adapter.backend;

    // 4. Start Named Pipe IPC server on its background Tokio runtime.
    let full_pipe = pipe_path(&args.pipe);
    let (cmd_rx, shutdown_tx, ipc_thread) =
        start_ipc_server(full_pipe).context("failed to start Named Pipe IPC server")?;

    let stop_flag = Arc::new(AtomicBool::new(false));
    install_ctrlc_handler(stop_flag.clone());

    info!(
        mode = %state.host_mode,
        topology = %state.topology,
        monitors = state.monitors.len(),
        target_fps = state.target_fps,
        gpu = %state.gpu_adapter,
        backend = %state.gpu_backend,
        "vesper-daemon ready"
    );

    // 5. Main Win32 message + Watcher + frame-paced render loop.
    let start_time = Instant::now();
    let mut last_frame_time = Instant::now();
    let mut fps_window_start = Instant::now();
    let mut fps_window_frames: u64 = 0;

    while !stop_flag.load(Ordering::Relaxed) {
        let frame_start = Instant::now();

        // 5a. Pump Win32 messages & react to display/Explorer/session/power events.
        let mut need_rebuild = false;
        let mut watcher_changed = false;
        for event in host.poll_events() {
            match event {
                HostEvent::DisplayChanged => {
                    info!("handling display configuration change");
                    need_rebuild = true;
                }
                HostEvent::ExplorerRestarted => {
                    info!("handling Explorer restart (TaskbarCreated)");
                    need_rebuild = true;
                }
                HostEvent::SessionLocked => {
                    watcher.set_session_locked(true);
                    watcher_changed = true;
                }
                HostEvent::SessionUnlocked => {
                    watcher.set_session_locked(false);
                    watcher_changed = true;
                }
                HostEvent::DisplayPowerChanged { on } => {
                    watcher.set_display_off(!on);
                    watcher_changed = true;
                }
                HostEvent::PowerStatusChanged => {
                    watcher.refresh_power_now();
                    watcher_changed = true;
                }
                HostEvent::WindowResized {
                    hwnd,
                    width,
                    height,
                } => {
                    if let Some(win) = host.windows_mut().iter_mut().find(|w| w.hwnd_raw() == hwnd) {
                        win.update_size(width, height);
                        renderer.resize(win.monitor_id(), width, height);
                    }
                }
                HostEvent::CloseRequested => {
                    info!("preview window closed by user");
                    stop_flag.store(true, Ordering::SeqCst);
                }
            }
        }

        if watcher_changed {
            let decision = watcher.evaluate_now(state.target_fps);
            if state.apply_watcher_decision(&decision).is_some() {
                sync_renderer_pause(&state, &mut renderer);
            }
        }

        // 5b. Periodic Win32 Watcher poll (fullscreen + battery saver, ~300 ms).
        if let Some(decision) = watcher.poll_if_due(state.target_fps) {
            if state.apply_watcher_decision(&decision).is_some() {
                sync_renderer_pause(&state, &mut renderer);
            }
        }

        if need_rebuild {
            // IMPORTANT: Drop wgpu swapchain surfaces BEFORE destroying old HWNDs!
            renderer.clear_surfaces();
            match host.rebuild_surfaces() {
                Ok(()) => {
                    state.host_mode = host.mode();
                    state.topology = host.topology();
                    state.sync_monitors(host.monitors().to_vec());
                    match build_surface_specs(&host, &state) {
                        Ok(new_specs) => {
                            if let Err(err) = unsafe { renderer.rebuild_surfaces(&new_specs) } {
                                error!(error = %err, "failed to rebuild wgpu surfaces after desktop change");
                            }
                            sync_renderer_pause(&state, &mut renderer);
                        }
                        Err(err) => error!(error = %err, "failed to gather surface handles"),
                    }
                }
                Err(err) => {
                    warn!(error = %err, "desktop surface rebuild failed; remaining in fallback mode");
                    state.host_mode = host.mode();
                    state.topology = host.topology();
                    state.sync_monitors(host.monitors().to_vec());
                }
            }
        }

        // 5c. Process all pending IPC requests from CLI/UI clients.
        while let Ok(cmd) = cmd_rx.try_recv() {
            let should_quit = handle_ipc_command(cmd, &mut state, &mut watcher, &mut renderer);
            if should_quit {
                stop_flag.store(true, Ordering::SeqCst);
                break;
            }
        }

        if stop_flag.load(Ordering::Relaxed) {
            break;
        }

        // 5d. Render one frame if active, or sleep cleanly when paused (zero GPU submissions / decoding).
        if state.is_paused() || state.host_mode == HostMode::FallbackStatic {
            state.measured_fps = 0.0;
            std::thread::sleep(Duration::from_millis(50));
            last_frame_time = Instant::now();
            fps_window_start = Instant::now();
            fps_window_frames = 0;
            continue;
        }

        let now = Instant::now();
        let elapsed_secs = now.duration_since(start_time).as_secs_f32();
        let delta_secs = now.duration_since(last_frame_time).as_secs_f32().min(0.25);
        last_frame_time = now;

        match renderer.render_frame(elapsed_secs, delta_secs) {
            Ok(metrics) => {
                if metrics.surfaces_presented > 0 {
                    state.frame_count += 1;
                    fps_window_frames += 1;
                }
            }
            Err(err) => {
                warn!(error = %err, "frame render error");
            }
        }

        let fps_elapsed = fps_window_start.elapsed().as_secs_f32();
        if fps_elapsed >= 1.0 {
            state.measured_fps = fps_window_frames as f32 / fps_elapsed;
            fps_window_frames = 0;
            fps_window_start = Instant::now();
        }

        // Pace loop to effective FPS (respecting battery throttling).
        let paced_fps = state.effective_fps.max(1);
        let frame_budget = Duration::from_secs_f64(1.0 / paced_fps as f64);
        let spent = frame_start.elapsed();
        if spent < frame_budget {
            std::thread::sleep(frame_budget - spent);
        }
    }

    // 6. Clean, ordered teardown:
    //    (a) stop IPC server, (b) drop wgpu swapchains & video decoders BEFORE destroying Win32 HWNDs,
    //    (c) drop DesktopHost (which refreshes the native Windows static wallpaper).
    info!("shutting down vesper-daemon cleanly");
    let _ = shutdown_tx.send(true);
    renderer.clear_surfaces();
    drop(renderer);
    drop(host);
    let _ = ipc_thread.join();

    Ok(())
}

fn handle_ipc_command(
    cmd: IpcCommand,
    state: &mut DaemonState,
    watcher: &mut Win32Watcher,
    renderer: &mut WgpuShaderBackend,
) -> bool {
    let mut should_shutdown = false;

    let response = match cmd.request {
        Request::Status => ResponseEnvelope::ok(Response::Status(
            state.snapshot(renderer.backend_name(), watcher.status()),
        )),
        Request::ListMonitors => ResponseEnvelope::ok(Response::Monitors {
            monitors: state.monitors.clone(),
        }),
        Request::ListShaders => ResponseEnvelope::ok(Response::Shaders {
            shaders: builtin_shaders().into_iter().map(|s| s.to_info()).collect(),
        }),
        Request::ApplyShader { shader_id, target } => match state.apply_shader(&target, &shader_id) {
            Ok(updates) => apply_renderer_updates(
                renderer,
                &updates,
                format!("applied shader '{shader_id}' to {} monitor(s)", updates.len()),
            ),
            Err(msg) => ResponseEnvelope::error("invalid_argument", msg),
        },
        Request::ApplyVideo {
            path,
            target,
            fit,
            muted,
        } => match state.apply_video(&target, &path, fit, muted) {
            Ok(updates) => apply_renderer_updates(
                renderer,
                &updates,
                format!(
                    "applied video '{}' ({fit}) to {} monitor(s)",
                    path,
                    updates.len()
                ),
            ),
            Err(msg) => ResponseEnvelope::error("invalid_argument", msg),
        },
        Request::Next { target } => match state.next_shader(&target) {
            Ok(updates) => {
                let summary = updates
                    .iter()
                    .map(|(m, s)| format!("{m}={}", s.label()))
                    .collect::<Vec<_>>()
                    .join(", ");
                apply_renderer_updates(renderer, &updates, format!("switched wallpaper: {summary}"))
            }
            Err(msg) => ResponseEnvelope::error("invalid_argument", msg),
        },
        Request::Pause { reason } => {
            state.add_pause_reason(reason);
            sync_renderer_pause(state, renderer);
            ResponseEnvelope::ok(Response::Ack {
                message: format!(
                    "paused (active reasons: {})",
                    format_reasons(&state.pause_reasons)
                ),
            })
        }
        Request::Resume { reason } => {
            state.remove_pause_reason(reason);
            sync_renderer_pause(state, renderer);
            if !state.is_paused() {
                ResponseEnvelope::ok(Response::Ack {
                    message: "resumed rendering".into(),
                })
            } else {
                ResponseEnvelope::ok(Response::Ack {
                    message: format!(
                        "cleared reason '{reason}', still paused due to: {}",
                        format_reasons(&state.pause_reasons)
                    ),
                })
            }
        }
        Request::SetFps { fps } => match state.set_fps(fps) {
            Ok(fps) => {
                let decision = watcher.evaluate_now(fps);
                state.apply_watcher_decision(&decision);
                ResponseEnvelope::ok(Response::Ack {
                    message: format!(
                        "target FPS set to {fps} (effective: {} FPS)",
                        state.effective_fps
                    ),
                })
            }
            Err(msg) => ResponseEnvelope::error("invalid_argument", msg),
        },
        Request::SetVolume { volume } => {
            let v = state.set_volume(volume);
            renderer.set_volume(v);
            ResponseEnvelope::ok(Response::Ack {
                message: format!("volume set to {}%", (v * 100.0).round() as u32),
            })
        }
        Request::SetMuted { muted } => {
            state.set_muted(muted);
            renderer.set_muted(muted);
            ResponseEnvelope::ok(Response::Ack {
                message: if muted {
                    "audio muted".into()
                } else {
                    "audio unmuted".into()
                },
            })
        }
        Request::SetWatcherPolicy {
            pause_on_fullscreen,
            pause_on_quns_busy,
            pause_on_session_lock,
            battery_policy,
        } => {
            let updated = state.update_watcher_policy(
                pause_on_fullscreen,
                pause_on_quns_busy,
                pause_on_session_lock,
                battery_policy,
            );
            watcher.set_policy(updated.clone());
            let decision = watcher.evaluate_now(state.target_fps);
            state.apply_watcher_decision(&decision);
            sync_renderer_pause(state, renderer);
            ResponseEnvelope::ok(Response::Ack {
                message: format!(
                    "updated watcher policy (fullscreen={}, session_lock={}, battery={})",
                    updated.pause_on_fullscreen,
                    updated.pause_on_session_lock,
                    updated.battery_policy
                ),
            })
        }
        Request::Shutdown => {
            should_shutdown = true;
            ResponseEnvelope::ok(Response::Ack {
                message: "daemon shutting down".into(),
            })
        }
    };

    let _ = cmd.reply.send(response);
    should_shutdown
}

fn apply_renderer_updates(
    renderer: &mut WgpuShaderBackend,
    updates: &[(vesper_protocol::MonitorId, WallpaperSource)],
    ok_message: String,
) -> ResponseEnvelope {
    for (mon_id, src) in updates {
        if let Err(err) = renderer.set_source(Some(mon_id), src) {
            return ResponseEnvelope::error("render_error", err.to_string());
        }
    }
    ResponseEnvelope::ok(Response::Ack {
        message: ok_message,
    })
}

fn format_reasons(reasons: &std::collections::BTreeSet<vesper_protocol::PauseReason>) -> String {
    if reasons.is_empty() {
        return "none".into();
    }
    reasons
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
