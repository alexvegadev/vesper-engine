#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ipc_server;
mod state;
mod tray;
mod ui_launcher;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::Parser;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;
use vesper_audio::{
    AudioLoopbackEngine, AutoMuteTracker, ExternalAudioMonitor, ExternalAudioState,
};
use vesper_host::{DesktopHost, HostEvent, WindowedConfig, current_os_version_string};
use vesper_protocol::{
    AudioStatus, DEFAULT_PIPE_NAME, HostMode, PauseReason, Request, Response, ResponseEnvelope,
    TargetMonitor, UiActivationCommand, VideoFit, WallpaperSource, pipe_path,
};
use vesper_render::{
    ReactiveFrameInput, RenderBackend, SurfaceAttachSpec, WgpuShaderBackend, builtin_shaders,
    find_builtin_shader, normalize_web_wallpaper_url,
};
use vesper_theme::{DwmThemeSync, build_palette_info};
use vesper_watcher::Win32Watcher;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, POINT};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateMutexW, CreateWaitableTimerExW,
    INFINITE, SetWaitableTimerEx, TIMER_ALL_ACCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, QS_ALLINPUT,
};
use windows::core::HSTRING;

use crate::ipc_server::{IpcCommand, start_ipc_server};
use crate::state::{DaemonState, PersistentConfig};
use crate::tray::{DaemonTrayHandle, TrayCommand, TrayStateSnapshot};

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

    /// Override initial shader preset (e.g. vesper-aurora, vesper-waves, vesper-dusk, vesper-spectrum).
    #[arg(long)]
    shader: Option<String>,

    /// Start immediately with a local video wallpaper file (MP4, WebM, MKV, MOV).
    #[arg(long)]
    video: Option<String>,

    /// Start immediately with an interactive HTML/WebGL wallpaper via Edge WebView2.
    #[arg(long)]
    web: Option<String>,

    /// Override target frame rate (1–240 FPS).
    #[arg(long)]
    fps: Option<u32>,

    /// Internal render scale for WGSL shaders (0.25–1.0, e.g. 0.75 cuts GPU work by 44%).
    #[arg(long)]
    shader_scale: Option<f32>,

    /// Override Named Pipe name (defaults to `vesper-engine-v1`).
    #[arg(long, default_value = DEFAULT_PIPE_NAME)]
    pipe: String,

    /// Do not load or write `%APPDATA%\vesper-engine\config.toml`.
    #[arg(long)]
    no_config: bool,

    /// Disable automatic fullscreen/battery/lock pausing (useful for automated tests).
    #[arg(long)]
    no_watcher: bool,

    /// Disable WASAPI audio loopback capture (useful for automated tests).
    #[arg(long)]
    no_audio: bool,

    /// Disable the Windows system tray icon and global hotkey (`Ctrl+Alt+Space`).
    #[arg(long)]
    no_tray: bool,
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

fn normalized_desktop_cursor(bounds: Option<(i32, i32, f32, f32)>) -> [f32; 2] {
    let Some((min_x, min_y, inv_span_x, inv_span_y)) = bounds else {
        return [0.5, 0.5];
    };
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_err() {
        return [0.5, 0.5];
    }
    [
        ((pt.x - min_x) as f32 * inv_span_x).clamp(0.0, 1.0),
        ((pt.y - min_y) as f32 * inv_span_y).clamp(0.0, 1.0),
    ]
}

/// Event-driven Win32 waiter for the daemon's main loop:
/// - Wakes in `< 1 ms` on any Win32 window message OR incoming Named Pipe IPC command.
/// - Uses a Windows `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` timer for sub-millisecond active
///   frame pacing without modifying the global system timer period (`timeBeginPeriod`).
struct DaemonWaiter {
    ipc_wake: HANDLE,
    frame_timer: Option<HANDLE>,
}

impl DaemonWaiter {
    fn new() -> Result<Self> {
        let ipc_wake = unsafe { CreateEventW(None, false, false, None) }
            .context("CreateEventW(ipc_wake) failed")?;
        let frame_timer = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        .ok();
        Ok(Self {
            ipc_wake,
            frame_timer,
        })
    }

    fn ipc_wake_raw(&self) -> usize {
        self.ipc_wake.0 as usize
    }

    /// Block with 0 Hz extraneous wakeups until either a Win32 message arrives, an IPC command
    /// signals `ipc_wake`, or `timeout` expires.
    fn wait_idle(&self, timeout: Duration) {
        let timeout_ms = timeout.as_millis().min(u32::MAX as u128 - 1) as u32;
        let handles = [self.ipc_wake];
        unsafe {
            let _ = MsgWaitForMultipleObjectsEx(
                Some(&handles),
                timeout_ms.max(1),
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
        }
    }

    /// Sub-millisecond frame pacing interruptible by IPC commands and Win32 events.
    fn wait_frame(&self, remaining: Duration) {
        if remaining < Duration::from_micros(200) {
            return;
        }
        if let Some(timer) = self.frame_timer {
            let due_100ns = -((remaining.as_nanos() / 100) as i64).max(1);
            let armed =
                unsafe { SetWaitableTimerEx(timer, &due_100ns, 0, None, None, None, 0) }.is_ok();
            if armed {
                let handles = [self.ipc_wake, timer];
                let safety_ms = remaining
                    .as_millis()
                    .saturating_add(50)
                    .min(INFINITE as u128 - 1) as u32;
                unsafe {
                    let _ = MsgWaitForMultipleObjectsEx(
                        Some(&handles),
                        safety_ms,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    );
                }
                return;
            }
        }
        std::thread::sleep(remaining);
    }
}

impl Drop for DaemonWaiter {
    fn drop(&mut self) {
        if let Some(timer) = self.frame_timer.take() {
            let _ = unsafe { CloseHandle(timer) };
        }
        let _ = unsafe { CloseHandle(self.ipc_wake) };
    }
}

fn sync_loopback_suspension(
    state: &DaemonState,
    renderer: &WgpuShaderBackend,
    audio_loopback: &AudioLoopbackEngine,
) {
    let suspend = state.is_paused()
        || state.host_mode == HostMode::FallbackStatic
        || !renderer.has_shader_surface();
    audio_loopback.set_suspended(suspend);
}

fn sync_renderer_pause(
    state: &DaemonState,
    renderer: &mut WgpuShaderBackend,
    audio_loopback: &AudioLoopbackEngine,
) {
    if state.is_paused() && !renderer.is_paused() {
        info!(reasons = %format_reasons(&state.pause_reasons), "pausing renderer");
        renderer.pause();
    } else if !state.is_paused() && renderer.is_paused() {
        info!("resuming renderer");
        renderer.resume();
    }
    sync_loopback_suspension(state, renderer, audio_loopback);
}

fn sync_effective_mute(
    state: &DaemonState,
    auto_mute: &AutoMuteTracker,
    renderer: &mut WgpuShaderBackend,
) {
    let effective_muted = state.muted || auto_mute.is_auto_muted();
    renderer.set_muted(effective_muted);
}

fn update_active_palette(state: &mut DaemonState, dwm: &mut DwmThemeSync, raw_rgb: [u8; 3]) {
    let mut info = build_palette_info(raw_rgb, false);
    info.synced_to_dwm = dwm.apply_accent(info.accent_rgb);
    state.palette = info;
}

fn build_tray_snapshot(state: &DaemonState) -> TrayStateSnapshot {
    let active_scene = state
        .monitors
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| state.monitors.first())
        .and_then(|m| state.assignments.get(&m.id))
        .map(WallpaperSource::label)
        .unwrap_or_else(|| "No wallpaper".into());

    let (status_header, tooltip) = if state.host_mode == HostMode::FallbackStatic {
        (
            "Vesper Engine — Static Fallback".to_string(),
            "Vesper Engine — Static Fallback".to_string(),
        )
    } else if state.is_paused() {
        let reasons = format_reasons(&state.pause_reasons);
        (
            format!("Vesper Engine — Paused ({reasons})"),
            format!("Vesper Engine — Paused ({reasons})"),
        )
    } else {
        (
            format!("Vesper Engine — Live · {active_scene}"),
            format!("Vesper Engine — Live · {active_scene}"),
        )
    };

    // Windows tray tooltip is capped at 127 UTF-16 code units.
    let tooltip_clamped = if tooltip.chars().count() > 120 {
        let mut s: String = tooltip.chars().take(117).collect();
        s.push_str("...");
        s
    } else {
        tooltip
    };

    TrayStateSnapshot {
        status_header,
        tooltip: tooltip_clamped,
        paused: state.is_paused(),
        muted: state.muted,
        startup_enabled: state.startup.enabled,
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
    if let Some(scale) = args.shader_scale {
        config.shader_render_scale = scale.clamp(0.25, 1.0);
    }
    if args.no_watcher {
        config.watcher_policy.pause_on_fullscreen = false;
        config.watcher_policy.pause_on_session_lock = false;
        config.watcher_policy.battery_policy = vesper_protocol::BatteryPolicy::Ignore;
    }
    if args.no_audio {
        config.audio_policy.loopback_enabled = false;
        config.audio_policy.auto_mute_on_external_audio = false;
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
    if let Some(web_url) = &args.web {
        let normalized = normalize_web_wallpaper_url(web_url)
            .with_context(|| format!("invalid web wallpaper '{web_url}'"))?;
        config.default_source = WallpaperSource::Web {
            url: normalized,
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

    // 2. Initialize authoritative DaemonState, Win32Watcher, WASAPI Audio, and DWM Theme Sync.
    let watcher_policy = config.watcher_policy.clone();
    let audio_loopback_init = config.audio_policy.loopback_enabled;
    let dwm_init = config.theme_policy.auto_theme_dwm;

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
    let audio_loopback = AudioLoopbackEngine::start(audio_loopback_init);
    let mut external_audio_monitor = ExternalAudioMonitor::new();
    let mut auto_mute = AutoMuteTracker::new(Duration::from_millis(1500));
    let mut last_external_audio = ExternalAudioState::default();
    let mut dwm_sync = DwmThemeSync::new(dwm_init);
    let own_pid = std::process::id();

    // Extract initial palette from the primary shader/source.
    if let Some(rgb) = state.primary_shader_accent() {
        update_active_palette(&mut state, &mut dwm_sync, rgb);
    }

    // 3. Initialize shared multi-monitor wgpu + Media Foundation + WebView2 renderer.
    let specs = build_surface_specs(&host, &state)?;
    let mut renderer = if specs.is_empty() {
        WgpuShaderBackend::new_headless().context("failed to initialize headless wgpu backend")?
    } else {
        // SAFETY: `renderer.clear_surfaces()` is explicitly called before `host` drops or rebuilds HWNDs.
        unsafe { WgpuShaderBackend::new(&specs) }
            .context("failed to initialize wgpu composite backend")?
    };
    renderer.set_shader_render_scale(state.config.shader_render_scale);
    renderer.set_volume(state.volume);
    sync_effective_mute(&state, &auto_mute, &mut renderer);

    let initial_decision = watcher.evaluate_now(state.target_fps);
    state.apply_watcher_decision(&initial_decision);
    sync_renderer_pause(&state, &mut renderer, &audio_loopback);

    let adapter = renderer.adapter_summary().clone();
    state.gpu_adapter = adapter.name;
    state.gpu_backend = adapter.backend;

    // 4. Start Named Pipe IPC server + Ctrl+C handler on a single current_thread Tokio runtime,
    //    and initialize the resident Windows system tray icon & global hotkey thread.
    state.startup = vesper_host::query_startup_status();
    let waiter = DaemonWaiter::new()?;
    let stop_flag = Arc::new(AtomicBool::new(false));
    let full_pipe = pipe_path(&args.pipe);
    let (cmd_rx, shutdown_tx, ipc_thread) = start_ipc_server(
        full_pipe,
        waiter.ipc_wake_raw(),
        Some(stop_flag.clone()),
    )
    .context("failed to start Named Pipe IPC server")?;

    let mut tray_handle = if args.no_tray || args.windowed {
        state.hotkey_label = "Disabled".into();
        None
    } else {
        let handle = DaemonTrayHandle::start(build_tray_snapshot(&state), waiter.ipc_wake_raw());
        state.hotkey_label = handle
            .as_ref()
            .map(|h| h.hotkey_label.clone())
            .unwrap_or_else(|| "Unavailable".into());
        handle
    };

    info!(
        mode = %state.host_mode,
        topology = %state.topology,
        monitors = state.monitors.len(),
        target_fps = state.target_fps,
        gpu = %state.gpu_adapter,
        backend = %state.gpu_backend,
        accent = %state.palette.accent_hex,
        "vesper-daemon ready"
    );

    // 5. Main Win32 message + Watcher + Audio + Theme + frame-paced render loop.
    let start_time = Instant::now();
    let mut last_frame_time = Instant::now();
    let mut fps_window_start = Instant::now();
    let mut fps_window_frames: u64 = 0;
    let mut last_audio_session_poll = Instant::now() - Duration::from_secs(1);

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

        let mut tray_dirty = false;

        if watcher_changed {
            let decision = watcher.evaluate_now(state.target_fps);
            if state.apply_watcher_decision(&decision).is_some() {
                sync_renderer_pause(&state, &mut renderer, &audio_loopback);
                tray_dirty = true;
            }
        }

        // 5b. Periodic Win32 Watcher poll (~300 ms; skipped when locked/display-off).
        if let Some(decision) = watcher.poll_if_due(state.target_fps) {
            if state.apply_watcher_decision(&decision).is_some() {
                sync_renderer_pause(&state, &mut renderer, &audio_loopback);
                tray_dirty = true;
            }
        }

        // 5c. Periodic external audio session poll (~350 ms) for automatic muting.
        // Skip entirely when paused, manually muted, or when no wallpaper produces audio.
        if last_audio_session_poll.elapsed() >= Duration::from_millis(350) {
            last_audio_session_poll = Instant::now();
            let should_poll_audio = state.config.audio_policy.auto_mute_on_external_audio
                && !state.is_paused()
                && !state.muted
                && renderer.has_unmuted_audio_surface();
            if should_poll_audio {
                last_external_audio = external_audio_monitor.detect(
                    own_pid,
                    state.config.audio_policy.audible_peak_threshold,
                );
            } else {
                last_external_audio = ExternalAudioState::default();
            }
            if let Some(now_auto_muted) = auto_mute.update(
                should_poll_audio,
                &last_external_audio,
                Instant::now(),
            ) {
                info!(
                    auto_muted = now_auto_muted,
                    external_app = ?auto_mute.last_app(),
                    "audio auto-mute state changed"
                );
                sync_effective_mute(&state, &auto_mute, &mut renderer);
            }
        }

        if need_rebuild {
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
                            sync_renderer_pause(&state, &mut renderer, &audio_loopback);
                            sync_effective_mute(&state, &auto_mute, &mut renderer);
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
            tray_dirty = true;
        }

        // 5c-bis. Process system tray icon & global hotkey commands.
        if let Some(tray) = &tray_handle {
            while let Some(tray_cmd) = tray.try_recv() {
                match tray_cmd {
                    TrayCommand::OpenMainWindow => {
                        ui_launcher::dispatch_ui_command_async(
                            &args.pipe,
                            UiActivationCommand::OpenMain,
                        );
                    }
                    TrayCommand::ToggleQuickSwitcher => {
                        ui_launcher::dispatch_ui_command_async(
                            &args.pipe,
                            UiActivationCommand::ToggleHud,
                        );
                    }
                    TrayCommand::NextWallpaper => {
                        match state.next_shader(&TargetMonitor::All) {
                            Ok(updates) => {
                                let _ = apply_renderer_updates(
                                    &mut renderer,
                                    &updates,
                                    "tray next wallpaper".into(),
                                );
                                if let Some(rgb) = state.primary_shader_accent() {
                                    update_active_palette(&mut state, &mut dwm_sync, rgb);
                                }
                                sync_loopback_suspension(&state, &renderer, &audio_loopback);
                                tray_dirty = true;
                            }
                            Err(err) => warn!(error = %err, "tray next wallpaper failed"),
                        }
                    }
                    TrayCommand::TogglePause => {
                        if state.is_paused() {
                            state.remove_pause_reason(PauseReason::Manual);
                        } else {
                            state.add_pause_reason(PauseReason::Manual);
                        }
                        sync_renderer_pause(&state, &mut renderer, &audio_loopback);
                        tray_dirty = true;
                    }
                    TrayCommand::ToggleMute => {
                        state.set_muted(!state.muted);
                        sync_effective_mute(&state, &auto_mute, &mut renderer);
                        tray_dirty = true;
                    }
                    TrayCommand::SetStartup(enabled) => {
                        match vesper_host::set_startup_enabled(enabled) {
                            Ok(status) => state.startup = status,
                            Err(err) => {
                                warn!(error = %err, "tray startup toggle failed");
                                state.startup = vesper_host::query_startup_status();
                            }
                        }
                        tray_dirty = true;
                    }
                    TrayCommand::QuitAll => {
                        info!("Quit Vesper Engine selected from tray; stopping UI and daemon");
                        ui_launcher::notify_ui_quit_sync(&args.pipe);
                        stop_flag.store(true, Ordering::SeqCst);
                        break;
                    }
                }
            }
        }

        // 5d. Process all pending IPC requests from CLI/UI clients.
        while let Ok(cmd) = cmd_rx.try_recv() {
            tray_dirty = true;
            let should_quit = handle_ipc_command(
                cmd,
                &mut state,
                &mut watcher,
                &audio_loopback,
                &mut auto_mute,
                &last_external_audio,
                &mut dwm_sync,
                &mut renderer,
            );
            if should_quit {
                stop_flag.store(true, Ordering::SeqCst);
                break;
            }
        }

        if tray_dirty && let Some(tray) = &mut tray_handle {
            tray.sync_state(build_tray_snapshot(&state));
        }

        if stop_flag.load(Ordering::Relaxed) {
            break;
        }

        // 5e. Render one frame if active, or wait event-driven when paused (zero GPU submissions / decoding).
        if state.is_paused() || state.host_mode == HostMode::FallbackStatic {
            state.measured_fps = 0.0;
            let next_wait = watcher.time_until_next_poll().max(Duration::from_millis(10));
            waiter.wait_idle(next_wait);
            last_frame_time = Instant::now();
            fps_window_start = Instant::now();
            fps_window_frames = 0;
            continue;
        }

        // Feed live WASAPI FFT spectrum + cursor parallax only when a WGSL shader is active.
        if renderer.has_shader_surface() {
            let spec = audio_loopback.snapshot();
            let cursor_norm = normalized_desktop_cursor(state.virtual_desktop_bounds);
            renderer.set_reactive_input(ReactiveFrameInput {
                cursor_norm,
                audio_level: spec.level,
                bass: spec.bass,
                mid: spec.mid,
                treble: spec.treble,
                bands: spec.bands,
            });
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
                if let Some(video_rgb) = renderer.take_video_accent() {
                    update_active_palette(&mut state, &mut dwm_sync, video_rgb);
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

        if !renderer.needs_continuous_frame_pacing() {
            // All surfaces are settled static images or native WebView2 DirectComposition:
            // sleep event-driven until the next watcher/audio check, Win32 event, or IPC command.
            let mut next_wait = watcher.time_until_next_poll();
            let audio_poll_active = state.config.audio_policy.auto_mute_on_external_audio
                && !state.muted
                && renderer.has_unmuted_audio_surface();
            if audio_poll_active {
                let audio_rem = Duration::from_millis(350)
                    .saturating_sub(last_audio_session_poll.elapsed());
                next_wait = next_wait.min(audio_rem);
            }
            waiter.wait_idle(next_wait.max(Duration::from_millis(10)));
            continue;
        }

        let paced_fps = state.effective_fps.max(1);
        let frame_budget = Duration::from_secs_f64(1.0 / paced_fps as f64);
        let spent = frame_start.elapsed();
        if spent < frame_budget {
            waiter.wait_frame(frame_budget - spent);
        }
    }

    // 6. Clean, ordered teardown:
    //    (a) drop tray & global hotkey thread immediately so tray icon vanishes cleanly,
    //    (b) stop IPC server, (c) restore original Windows DWM accent if synced,
    //    (d) stop WASAPI loopback, (e) drop wgpu swapchains, video decoders & WebView2 BEFORE HWNDs,
    //    (f) drop DesktopHost (which refreshes the native Windows static wallpaper).
    info!("shutting down vesper-daemon cleanly");
    drop(tray_handle);
    let _ = shutdown_tx.send(true);
    let _ = ipc_thread.join();
    drop(waiter);
    dwm_sync.restore_original();
    drop(audio_loopback);
    renderer.clear_surfaces();
    drop(renderer);
    drop(host);

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_ipc_command(
    cmd: IpcCommand,
    state: &mut DaemonState,
    watcher: &mut Win32Watcher,
    audio_loopback: &AudioLoopbackEngine,
    auto_mute: &mut AutoMuteTracker,
    last_external_audio: &ExternalAudioState,
    dwm_sync: &mut DwmThemeSync,
    renderer: &mut WgpuShaderBackend,
) -> bool {
    let mut should_shutdown = false;

    let response = match cmd.request {
        Request::Status => {
            state.startup = vesper_host::query_startup_status();
            let spec = audio_loopback.snapshot();
            let audio_status = AudioStatus {
                loopback_active: audio_loopback.is_active(),
                level: spec.level,
                bass: spec.bass,
                mid: spec.mid,
                treble: spec.treble,
                external_audio_detected: last_external_audio.audible,
                external_audio_app: auto_mute
                    .last_app()
                    .map(ToString::to_string)
                    .or_else(|| last_external_audio.app_name.clone()),
                auto_muted: auto_mute.is_auto_muted(),
                policy: state.config.audio_policy.clone(),
            };
            ResponseEnvelope::ok(Response::Status(state.snapshot(
                renderer.backend_name(),
                watcher.status(),
                audio_status,
            )))
        }
        Request::ListMonitors => ResponseEnvelope::ok(Response::Monitors {
            monitors: state.monitors.clone(),
        }),
        Request::ListShaders => ResponseEnvelope::ok(Response::Shaders {
            shaders: builtin_shaders().into_iter().map(|s| s.to_info()).collect(),
        }),
        Request::ApplyShader { shader_id, target } => match state.apply_shader(&target, &shader_id) {
            Ok(updates) => {
                let resp = apply_renderer_updates(
                    renderer,
                    &updates,
                    format!("applied shader '{shader_id}' to {} monitor(s)", updates.len()),
                );
                if let Some(rgb) = state.primary_shader_accent() {
                    update_active_palette(state, dwm_sync, rgb);
                }
                resp
            }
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
        Request::ApplyWeb { url, target, muted } => match state.apply_web(&target, &url, muted) {
            Ok(updates) => {
                let resp = apply_renderer_updates(
                    renderer,
                    &updates,
                    format!("applied web wallpaper '{}' to {} monitor(s)", url, updates.len()),
                );
                if let Some(rgb) = state.primary_shader_accent() {
                    update_active_palette(state, dwm_sync, rgb);
                }
                resp
            }
            Err(msg) => ResponseEnvelope::error("invalid_argument", msg),
        },
        Request::ApplyImage { path, target, fit } => match state.apply_image(&target, &path, fit) {
            Ok(updates) => {
                let resp = apply_renderer_updates(
                    renderer,
                    &updates,
                    format!("applied image '{}' ({fit}) to {} monitor(s)", path, updates.len()),
                );
                if let Some(rgb) = renderer.take_video_accent() {
                    update_active_palette(state, dwm_sync, rgb);
                }
                resp
            }
            Err(msg) => ResponseEnvelope::error("invalid_argument", msg),
        },
        Request::ApplyPackage {
            package_dir,
            target,
        } => match state.apply_package(&target, &package_dir) {
            Ok((title, updates)) => {
                let resp = apply_renderer_updates(
                    renderer,
                    &updates,
                    format!("applied package '{title}' to {} monitor(s)", updates.len()),
                );
                if let Some(rgb) = renderer
                    .take_video_accent()
                    .or_else(|| state.primary_shader_accent())
                {
                    update_active_palette(state, dwm_sync, rgb);
                }
                resp
            }
            Err(msg) => ResponseEnvelope::error("invalid_argument", msg),
        },
        Request::Next { target } => match state.next_shader(&target) {
            Ok(updates) => {
                let summary = updates
                    .iter()
                    .map(|(m, s)| format!("{m}={}", s.label()))
                    .collect::<Vec<_>>()
                    .join(", ");
                let resp = apply_renderer_updates(
                    renderer,
                    &updates,
                    format!("switched wallpaper: {summary}"),
                );
                if let Some(rgb) = state.primary_shader_accent() {
                    update_active_palette(state, dwm_sync, rgb);
                }
                resp
            }
            Err(msg) => ResponseEnvelope::error("invalid_argument", msg),
        },
        Request::Pause { reason } => {
            state.add_pause_reason(reason);
            sync_renderer_pause(state, renderer, audio_loopback);
            ResponseEnvelope::ok(Response::Ack {
                message: format!(
                    "paused (active reasons: {})",
                    format_reasons(&state.pause_reasons)
                ),
            })
        }
        Request::Resume { reason } => {
            state.remove_pause_reason(reason);
            sync_renderer_pause(state, renderer, audio_loopback);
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
            sync_effective_mute(state, auto_mute, renderer);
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
            sync_renderer_pause(state, renderer, audio_loopback);
            ResponseEnvelope::ok(Response::Ack {
                message: format!(
                    "updated watcher policy (fullscreen={}, session_lock={}, battery={})",
                    updated.pause_on_fullscreen,
                    updated.pause_on_session_lock,
                    updated.battery_policy
                ),
            })
        }
        Request::SetAudioPolicy {
            loopback_enabled,
            auto_mute_on_external_audio,
        } => {
            let updated = state.update_audio_policy(loopback_enabled, auto_mute_on_external_audio);
            audio_loopback.set_enabled(updated.loopback_enabled);
            if !updated.auto_mute_on_external_audio {
                auto_mute.update(false, &ExternalAudioState::default(), Instant::now());
                sync_effective_mute(state, auto_mute, renderer);
            }
            ResponseEnvelope::ok(Response::Ack {
                message: format!(
                    "updated audio policy (loopback={}, auto_mute={})",
                    updated.loopback_enabled, updated.auto_mute_on_external_audio
                ),
            })
        }
        Request::SetAutoTheme { enabled } => {
            state.set_auto_theme_dwm(enabled);
            dwm_sync.set_enabled(enabled);
            let rgb = state.palette.accent_rgb;
            let synced = if enabled {
                dwm_sync.apply_accent(rgb)
            } else {
                false
            };
            state.palette.synced_to_dwm = synced;
            ResponseEnvelope::ok(Response::Ack {
                message: if enabled {
                    format!(
                        "Windows DWM accent sync enabled ({})",
                        state.palette.accent_hex
                    )
                } else {
                    "Windows DWM accent sync disabled and original accent restored".into()
                },
            })
        }
        Request::SetStartup { enabled } => match vesper_host::set_startup_enabled(enabled) {
            Ok(status) => {
                state.startup = status;
                ResponseEnvelope::ok(Response::Ack {
                    message: if enabled {
                        "Windows logon startup enabled".into()
                    } else {
                        "Windows logon startup disabled".into()
                    },
                })
            }
            Err(err) => ResponseEnvelope::error("startup_error", err.to_string()),
        },
        Request::Shutdown => {
            should_shutdown = true;
            ResponseEnvelope::ok(Response::Ack {
                message: "daemon shutting down".into(),
            })
        }
    };

    let _ = cmd.reply.send(response);
    // Keep WASAPI loopback parked whenever no active surface renders an audio-reactive shader.
    sync_loopback_suspension(state, renderer, audio_loopback);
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
