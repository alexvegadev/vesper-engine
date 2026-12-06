use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::ClientOptions;
use vesper_host::{enable_per_monitor_v2_dpi, enumerate_monitors, probe_desktop_topology};
use vesper_protocol::{
    BatteryPolicy, DEFAULT_PIPE_NAME, MonitorId, PauseReason, Request, RequestEnvelope, Response,
    ResponseEnvelope, TargetMonitor, VideoFit, decode_line, encode_line, pipe_path,
};

const ERROR_PIPE_BUSY: i32 = 231;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliVideoFit {
    Cover,
    Contain,
    Stretch,
}

impl From<CliVideoFit> for VideoFit {
    fn from(v: CliVideoFit) -> Self {
        match v {
            CliVideoFit::Cover => VideoFit::Cover,
            CliVideoFit::Contain => VideoFit::Contain,
            CliVideoFit::Stretch => VideoFit::Stretch,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "vesper-cli",
    version,
    about = "Command-line controller and diagnostic tool for Vesper Engine"
)]
struct Cli {
    /// Named Pipe name to connect to (defaults to `vesper-engine-v1`).
    #[arg(long, global = true, default_value = DEFAULT_PIPE_NAME)]
    pipe: String,

    /// Emit raw JSON responses for scripting.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Query live daemon status, GPU info, Watcher telemetry, monitors, and pause state.
    Status,
    /// List monitors tracked by the running daemon.
    Monitors,
    /// List built-in shader presets available in the daemon.
    Shaders,
    /// Apply a built-in shader to all monitors, the primary monitor, or a specific display ID.
    Apply {
        /// Shader ID (e.g. `vesper-aurora`, `vesper-waves`, `vesper-dusk`).
        shader_id: String,
        /// Target monitor: `all`, `primary`, or a device name like `\\.\DISPLAY1`.
        #[arg(long, default_value = "all")]
        monitor: String,
    },
    /// Apply a local hardware-decoded video wallpaper (MP4, WebM, MKV, MOV).
    ApplyVideo {
        /// Path to a local video file.
        path: String,
        /// Target monitor: `all`, `primary`, or a device name like `\\.\DISPLAY1`.
        #[arg(long, default_value = "all")]
        monitor: String,
        /// Aspect-ratio scaling mode.
        #[arg(long, value_enum, default_value_t = CliVideoFit::Cover)]
        fit: CliVideoFit,
        /// Play video audio (muted by default).
        #[arg(long)]
        unmuted: bool,
    },
    /// Apply an interactive HTML/CSS/JS/WebGL wallpaper via Edge WebView2.
    ApplyWeb {
        /// Local `.html` file path or `https://` URL.
        url: String,
        /// Target monitor: `all`, `primary`, or a device name like `\\.\DISPLAY1`.
        #[arg(long, default_value = "all")]
        monitor: String,
        /// Allow web audio playback (muted by default).
        #[arg(long)]
        unmuted: bool,
    },
    /// Cycle to the next built-in shader.
    Next {
        /// Target monitor: `all`, `primary`, or a device name like `\\.\DISPLAY1`.
        #[arg(long, default_value = "all")]
        monitor: String,
    },
    /// Pause live wallpaper rendering (adds `manual` pause reason).
    Pause,
    /// Resume live wallpaper rendering (clears `manual` pause reason).
    Resume,
    /// Change the daemon's target frame rate (1–240 FPS).
    Fps { fps: u32 },
    /// Set video wallpaper volume (0–100%).
    Volume { percent: u8 },
    /// Mute video wallpaper audio.
    Mute,
    /// Unmute video wallpaper audio.
    Unmute,
    /// Update Win32 Watcher resource-saving rules at runtime.
    Policy {
        /// Pause automatically when a fullscreen game/app is active (`true` / `false`).
        #[arg(long)]
        fullscreen: Option<bool>,
        /// Also treat `QUNS_BUSY` as fullscreen (`true` / `false`).
        #[arg(long)]
        quns_busy: Option<bool>,
        /// Pause automatically when the Windows session is locked (`true` / `false`).
        #[arg(long)]
        session_lock: Option<bool>,
        /// Battery behavior: `pause`, `ignore`, or `throttle:<fps>` (e.g. `throttle:30`).
        #[arg(long)]
        battery: Option<String>,
    },
    /// Configure WASAPI audio loopback FFT capture and external audio auto-mute.
    Audio {
        /// Enable or disable WASAPI loopback capture for audio-reactive shaders.
        #[arg(long)]
        loopback: Option<bool>,
        /// Enable or disable automatic muting when another app plays audible audio.
        #[arg(long)]
        auto_mute: Option<bool>,
    },
    /// Enable or disable opt-in Windows DWM accent color sync (WCAG AA checked; restores on disable/exit).
    AutoTheme {
        /// `true` to enable DWM accent sync, `false` to disable and restore original accent.
        enabled: bool,
    },
    /// Cleanly stop the running `vesper-daemon` and restore the native wallpaper.
    Shutdown,
    /// Inspect local Windows build, Explorer Progman/WorkerW hierarchy, and monitors (no daemon required).
    Probe {
        /// Send `0x052C` to `Progman` before inspecting so Explorer spawns `WorkerW`.
        #[arg(long)]
        spawn_workerw: bool,
    },
}

fn parse_target_monitor(raw: &str) -> TargetMonitor {
    match raw.to_ascii_lowercase().as_str() {
        "all" => TargetMonitor::All,
        "primary" => TargetMonitor::Primary,
        _ => TargetMonitor::Id(MonitorId::new(raw)),
    }
}

fn parse_battery_policy(raw: &str) -> Result<BatteryPolicy> {
    let lower = raw.to_ascii_lowercase();
    if lower == "pause" {
        return Ok(BatteryPolicy::Pause);
    }
    if lower == "ignore" {
        return Ok(BatteryPolicy::Ignore);
    }
    if let Some(fps_str) = lower.strip_prefix("throttle:") {
        let fps: u32 = fps_str
            .parse()
            .with_context(|| format!("invalid throttle FPS '{fps_str}'"))?;
        if !(1..=240).contains(&fps) {
            bail!("throttle FPS must be between 1 and 240");
        }
        return Ok(BatteryPolicy::ThrottleFps(fps));
    }
    bail!("invalid battery policy '{raw}' (expected 'pause', 'ignore', or 'throttle:<fps>')")
}

async fn send_request(pipe_name: &str, request: Request) -> Result<ResponseEnvelope> {
    let full_path = pipe_path(pipe_name);
    let mut attempts = 0;

    let client = loop {
        match ClientOptions::new().open(&full_path) {
            Ok(c) => break c,
            Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempts < 10 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(err) => {
                return Err(err).with_context(|| {
                    format!(
                        "could not connect to vesper-daemon at '{full_path}' (is vesper-daemon running?)"
                    )
                });
            }
        }
    };

    let (read_half, mut write_half) = tokio::io::split(client);
    let encoded = encode_line(&RequestEnvelope::new(request))?;
    write_half.write_all(encoded.as_bytes()).await?;
    write_half.flush().await?;

    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    let bytes = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line))
        .await
        .context("timed out waiting for response from vesper-daemon")??;

    if bytes == 0 {
        bail!("vesper-daemon closed the pipe without sending a response");
    }

    let envelope: ResponseEnvelope = decode_line(&line)?;
    Ok(envelope)
}

fn run_local_probe(spawn_workerw: bool) -> Result<()> {
    enable_per_monitor_v2_dpi();
    let report = probe_desktop_topology(spawn_workerw);
    let monitors = enumerate_monitors().unwrap_or_default();

    println!("=== Vesper Engine Desktop Host Probe ===");
    println!("OS Version : {} (build {})", report.os_version, report.os_build);
    println!("Topology   : {}", report.topology);
    if let Some(p) = &report.progman {
        println!("Progman    : {p}");
    } else {
        println!("Progman    : <not found>");
    }
    if let Some(d) = &report.defview {
        println!("DefView    : {d}");
    } else {
        println!("DefView    : <not found>");
    }
    if let Some(w) = &report.workerw {
        println!("WorkerW    : {w}");
    } else {
        println!("WorkerW    : <not found>");
    }

    if !report.progman_children.is_empty() {
        println!("\nProgman children ({}):", report.progman_children.len());
        for child in &report.progman_children {
            println!("  - {child}");
        }
    }

    if !report.top_level_workerw.is_empty() {
        println!("\nTop-level WorkerW windows ({}):", report.top_level_workerw.len());
        for w in &report.top_level_workerw {
            println!("  - {w}");
        }
    }

    println!("\nMonitors ({}):", monitors.len());
    for m in &monitors {
        println!(
            "  - {} [{}] {}x{} at ({}, {}) | DPI {}x{} ({}%)",
            m.id,
            if m.is_primary { "PRIMARY" } else { "SECONDARY" },
            m.bounds.width,
            m.bounds.height,
            m.bounds.x,
            m.bounds.y,
            m.dpi_x,
            m.dpi_y,
            m.scale_percent
        );
    }

    if !report.notes.is_empty() {
        println!("\nNotes:");
        for note in &report.notes {
            println!("  * {note}");
        }
    }

    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    if let Command::Probe { spawn_workerw } = cli.command {
        return run_local_probe(spawn_workerw);
    }

    let request = match cli.command {
        Command::Status => Request::Status,
        Command::Monitors => Request::ListMonitors,
        Command::Shaders => Request::ListShaders,
        Command::Apply { shader_id, monitor } => Request::ApplyShader {
            shader_id,
            target: parse_target_monitor(&monitor),
        },
        Command::ApplyVideo {
            path,
            monitor,
            fit,
            unmuted,
        } => Request::ApplyVideo {
            path,
            target: parse_target_monitor(&monitor),
            fit: fit.into(),
            muted: !unmuted,
        },
        Command::ApplyWeb {
            url,
            monitor,
            unmuted,
        } => Request::ApplyWeb {
            url,
            target: parse_target_monitor(&monitor),
            muted: !unmuted,
        },
        Command::Next { monitor } => Request::Next {
            target: parse_target_monitor(&monitor),
        },
        Command::Pause => Request::Pause {
            reason: PauseReason::Manual,
        },
        Command::Resume => Request::Resume {
            reason: PauseReason::Manual,
        },
        Command::Fps { fps } => Request::SetFps { fps },
        Command::Volume { percent } => Request::SetVolume {
            volume: (percent.min(100) as f32) / 100.0,
        },
        Command::Mute => Request::SetMuted { muted: true },
        Command::Unmute => Request::SetMuted { muted: false },
        Command::Policy {
            fullscreen,
            quns_busy,
            session_lock,
            battery,
        } => Request::SetWatcherPolicy {
            pause_on_fullscreen: fullscreen,
            pause_on_quns_busy: quns_busy,
            pause_on_session_lock: session_lock,
            battery_policy: battery.as_deref().map(parse_battery_policy).transpose()?,
        },
        Command::Audio {
            loopback,
            auto_mute,
        } => Request::SetAudioPolicy {
            loopback_enabled: loopback,
            auto_mute_on_external_audio: auto_mute,
        },
        Command::AutoTheme { enabled } => Request::SetAutoTheme { enabled },
        Command::Shutdown => Request::Shutdown,
        Command::Probe { .. } => unreachable!(),
    };

    let envelope = send_request(&cli.pipe, request).await?;

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&envelope)?);
        if matches!(envelope.response, Response::Error { .. }) {
            std::process::exit(1);
        }
        return Ok(());
    }

    match envelope.response {
        Response::Status(s) => {
            let pause_str = if s.paused {
                let reasons: Vec<String> = s.pause_reasons.iter().map(ToString::to_string).collect();
                format!("PAUSED ({})", reasons.join(", "))
            } else {
                "RUNNING".to_string()
            };
            let power_str = match (s.watcher.ac_power, s.watcher.battery_percent) {
                (Some(true), Some(pct)) => format!("AC ({pct}%)"),
                (Some(true), None) => "AC (desktop)".to_string(),
                (Some(false), Some(pct)) => format!("Battery ({pct}%)"),
                (Some(false), None) => "Battery".to_string(),
                _ => "Unknown".to_string(),
            };
            let fs_str = if s.watcher.fullscreen_active {
                format!(
                    "ACTIVE ({})",
                    s.watcher.fullscreen_source.as_deref().unwrap_or("unknown")
                )
            } else {
                "none".to_string()
            };

            println!("Vesper Daemon Status (protocol v{})", s.protocol_version);
            println!("  OS         : {}", s.os_version);
            println!("  Host Mode  : {}", s.host_mode);
            println!("  Topology   : {}", s.topology);
            println!("  State      : {pause_str}");
            println!("  GPU        : {} ({})", s.gpu_adapter, s.gpu_backend);
            println!(
                "  FPS        : {:.1} / {} effective ({} target, frames: {})",
                s.measured_fps, s.watcher.effective_fps, s.target_fps, s.frame_count
            );
            println!(
                "  Audio      : {}% ({}) | loopback={} lvl={:.2} (B:{:.2} M:{:.2} T:{:.2}) | auto_mute={}{}",
                (s.volume * 100.0).round() as u32,
                if s.muted { "muted" } else { "unmuted" },
                s.audio.loopback_active,
                s.audio.level,
                s.audio.bass,
                s.audio.mid,
                s.audio.treble,
                s.audio.auto_muted,
                s.audio
                    .external_audio_app
                    .as_deref()
                    .map(|a| format!(" ({a})"))
                    .unwrap_or_default()
            );
            println!(
                "  Theme      : accent={} (dark {:.1}:1 {} | light {:.1}:1 {}) dwm_sync={}",
                s.palette.accent_hex,
                s.palette.contrast_on_dark,
                if s.palette.wcag_aa_dark { "AA" } else { "fail" },
                s.palette.contrast_on_light,
                if s.palette.wcag_aa_light { "AA" } else { "fail" },
                s.palette.synced_to_dwm
            );
            println!(
                "  Watcher    : power={power_str} saver={} lock={} display_off={} fullscreen={fs_str}",
                s.watcher.battery_saver_active,
                s.watcher.session_locked,
                s.watcher.display_off
            );
            println!(
                "  Policy     : fullscreen={} session_lock={} battery={}",
                s.watcher.policy.pause_on_fullscreen,
                s.watcher.policy.pause_on_session_lock,
                s.watcher.policy.battery_policy
            );
            println!("  Monitors   : {}", s.monitors.len());
            for m in &s.monitors {
                let assigned = s
                    .assignments
                    .iter()
                    .find(|a| a.monitor_id == m.id)
                    .map(|a| format!("{} [{}]", a.source.label(), a.backend))
                    .unwrap_or_else(|| "<none>".into());
                println!(
                    "    - {} [{}] {}x{} @({}, {}) {}% -> {}",
                    m.id,
                    if m.is_primary { "PRIMARY" } else { "SECONDARY" },
                    m.bounds.width,
                    m.bounds.height,
                    m.bounds.x,
                    m.bounds.y,
                    m.scale_percent,
                    assigned
                );
            }
        }
        Response::Monitors { monitors } => {
            for m in monitors {
                println!(
                    "{} [{}] {}x{} @({}, {}) DPI={}x{} ({}%)",
                    m.id,
                    if m.is_primary { "PRIMARY" } else { "SECONDARY" },
                    m.bounds.width,
                    m.bounds.height,
                    m.bounds.x,
                    m.bounds.y,
                    m.dpi_x,
                    m.dpi_y,
                    m.scale_percent
                );
            }
        }
        Response::Shaders { shaders } => {
            for sh in shaders {
                println!("{:<16}  {:<16}  {}", sh.id, sh.name, sh.description);
            }
        }
        Response::Ack { message } => {
            println!("{message}");
        }
        Response::Error { code, message } => {
            eprintln!("error [{code}]: {message}");
            std::process::exit(1);
        }
    }

    Ok(())
}
