use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::ClientOptions;
use vesper_catalog::{
    CatalogClient, DEFAULT_GITHUB_REPO, UpdateApplyOutcome, UpdateClient, apply_verified_update,
    default_packages_dir, default_update_staging_dir, load_package_dir, pack_vesper_archive,
    scan_packages_dir, unpack_vesper_archive,
};
use vesper_host::{
    enable_per_monitor_v2_dpi, enumerate_monitors, probe_desktop_topology, query_startup_status,
    set_startup_enabled,
};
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
    /// Apply a local PNG/JPEG/WebP image wallpaper rendered natively via `wgpu`.
    ApplyImage {
        /// Path to a local image file.
        path: String,
        /// Target monitor: `all`, `primary`, or a device name like `\\.\DISPLAY1`.
        #[arg(long, default_value = "all")]
        monitor: String,
        /// Aspect-ratio scaling mode.
        #[arg(long, value_enum, default_value_t = CliVideoFit::Cover)]
        fit: CliVideoFit,
    },
    /// Browse and download wallpapers from online catalogs (Bing Daily, Wallhaven, open feeds).
    Catalog {
        #[command(subcommand)]
        action: CatalogSubcommand,
    },
    /// Inspect, apply, pack, or install Vesper `project.json` wallpaper packages and `.vesper` archives.
    Package {
        #[command(subcommand)]
        action: PackageSubcommand,
    },
    /// Check GitHub Releases for Vesper Engine updates, and optionally download & install.
    Update {
        /// GitHub repository in `owner/repo` format.
        #[arg(long, default_value = DEFAULT_GITHUB_REPO)]
        repo: String,

        /// Download, verify SHA-256, and apply the latest release automatically.
        #[arg(long)]
        install: bool,

        /// Reinstall even when already on the latest version (requires `--install`).
        #[arg(long)]
        force: bool,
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
    /// Inspect or configure starting `vesper-daemon` automatically at Windows logon.
    Startup {
        #[command(subcommand)]
        action: StartupSubcommand,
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

#[derive(Debug, Subcommand)]
enum CatalogSubcommand {
    /// Browse all 5 Aura wallpaper sources together (MotionBGS, LiveWallpapers4Free, Wallhaven, Bing Daily, DenverCoder1).
    All {
        /// Optional search query across all sources.
        #[arg(default_value = "")]
        query: String,
        #[arg(long, default_value_t = 1)]
        page: u32,
        /// Download the first matching result and apply it live.
        #[arg(long)]
        apply_first: bool,
    },
    /// Browse or search MotionBGS animated 4K/HD MP4 live wallpapers.
    Motionbgs {
        /// Search query (empty lists trending live wallpapers).
        #[arg(default_value = "")]
        query: String,
        #[arg(long, default_value_t = 1)]
        page: u32,
        /// Download the first matching live MP4 and apply it.
        #[arg(long)]
        apply_first: bool,
    },
    /// Browse or search LiveWallpapers4Free animated MP4 live wallpapers.
    Livewallpapers4free {
        /// Search query (empty lists latest live wallpapers).
        #[arg(default_value = "")]
        query: String,
        #[arg(long, default_value_t = 1)]
        page: u32,
        /// Download the first matching live MP4 and apply it.
        #[arg(long)]
        apply_first: bool,
    },
    /// List the latest Bing Daily UHD wallpapers.
    Bing {
        #[arg(long, default_value_t = 5)]
        count: usize,
        /// Download the top (today's) Bing Daily wallpaper into a package and apply it.
        #[arg(long)]
        apply_today: bool,
    },
    /// Search Wallhaven's SFW wallpaper catalog.
    Wallhaven {
        /// Search query (empty returns monthly toplist).
        #[arg(default_value = "")]
        query: String,
        #[arg(long, default_value_t = 1)]
        page: u32,
        /// Optional Wallhaven API key.
        #[arg(long)]
        api_key: Option<String>,
        /// Download the first matching result and apply it live.
        #[arg(long)]
        apply_first: bool,
    },
    /// Browse DenverCoder1's curated Minimalistic Wallpaper Collection.
    Denvercoder1 {
        /// Optional filter keyword.
        #[arg(default_value = "")]
        query: String,
        #[arg(long, default_value_t = 1)]
        page: u32,
        /// Download the first matching result and apply it live.
        #[arg(long)]
        apply_first: bool,
    },
}

#[derive(Debug, Subcommand)]
enum StartupSubcommand {
    /// Inspect current Windows logon startup registration and Task Manager approval state.
    Status,
    /// Register `vesper-daemon.exe` to start automatically at Windows logon.
    Enable,
    /// Remove Vesper Engine from Windows logon startup.
    Disable,
}

#[derive(Debug, Subcommand)]
enum PackageSubcommand {
    /// List installed `project.json` packages in `%LOCALAPPDATA%\vesper-engine\packages`.
    List,
    /// Validate and display a package directory's `project.json` manifest.
    Inspect { dir: String },
    /// Apply a `project.json` package directory to the running daemon.
    Apply {
        dir: String,
        #[arg(long, default_value = "all")]
        monitor: String,
    },
    /// Pack a `project.json` package directory into a portable `.vesper` archive.
    Pack { dir: String, out: String },
    /// Install a `.vesper` archive into `%LOCALAPPDATA%\vesper-engine\packages`.
    Install { archive: String },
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
    if let Command::Catalog { action } = cli.command {
        return run_catalog_command(&cli.pipe, action).await;
    }
    if let Command::Update {
        repo,
        install,
        force,
    } = cli.command
    {
        return run_update_command(&cli.pipe, cli.json, &repo, install, force).await;
    }
    if let Command::Package { action } = cli.command {
        return run_package_command(&cli.pipe, cli.json, action).await;
    }
    if let Command::Startup { action } = cli.command {
        return run_startup_command(&cli.pipe, cli.json, action).await;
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
        Command::ApplyImage { path, monitor, fit } => Request::ApplyImage {
            path,
            target: parse_target_monitor(&monitor),
            fit: fit.into(),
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
        Command::Probe { .. }
        | Command::Catalog { .. }
        | Command::Package { .. }
        | Command::Startup { .. }
        | Command::Update { .. } => unreachable!(),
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
            println!(
                "  Startup    : enabled={} matches_exe={} disabled_by_windows={} | hotkey={}",
                s.startup.enabled,
                s.startup.matches_current_exe,
                s.startup.disabled_by_windows,
                if s.hotkey_label.is_empty() {
                    "n/a"
                } else {
                    s.hotkey_label.as_str()
                }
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

async fn run_catalog_command(pipe: &str, action: CatalogSubcommand) -> Result<()> {
    let client = CatalogClient::new()?;
    let pkg_root = default_packages_dir();

    let (items, apply_first) = match action {
        CatalogSubcommand::All {
            query,
            page,
            apply_first,
        } => (client.fetch_all_aura_sources(&query, page).await?, apply_first),
        CatalogSubcommand::Motionbgs {
            query,
            page,
            apply_first,
        } => (client.fetch_motionbgs(&query, page).await?, apply_first),
        CatalogSubcommand::Livewallpapers4free {
            query,
            page,
            apply_first,
        } => (
            client.fetch_livewallpapers4free(&query, page, 18).await?,
            apply_first,
        ),
        CatalogSubcommand::Bing { count, apply_today } => {
            (client.fetch_bing_daily(count).await?, apply_today)
        }
        CatalogSubcommand::Wallhaven {
            query,
            page,
            api_key,
            apply_first,
        } => (
            client
                .search_wallhaven(&query, api_key.as_deref(), page)
                .await?,
            apply_first,
        ),
        CatalogSubcommand::Denvercoder1 {
            query,
            page,
            apply_first,
        } => (
            client.fetch_denvercoder1(&query, page, 20).await?,
            apply_first,
        ),
    };

    for (idx, item) in items.iter().take(15).enumerate() {
        println!(
            "[{}] [{}] {} — {} ({})",
            idx + 1,
            item.provider.short_label(),
            item.id,
            item.title,
            item.resolution
        );
    }

    if apply_first {
        if let Some(first) = items.first() {
            let pkg = client.download_to_package(first, &pkg_root).await?;
            println!("Downloaded package: {}", pkg.root_dir.display());
            let env = send_request(
                pipe,
                Request::ApplyPackage {
                    package_dir: pkg.root_dir.to_string_lossy().to_string(),
                    target: TargetMonitor::All,
                },
            )
            .await?;
            if let Response::Ack { message } = env.response {
                println!("{message}");
            }
        }
    }
    Ok(())
}

async fn run_package_command(pipe: &str, json: bool, action: PackageSubcommand) -> Result<()> {
    let root = default_packages_dir();
    match action {
        PackageSubcommand::List => {
            let pkgs = scan_packages_dir(&root);
            if pkgs.is_empty() {
                println!("No packages installed in {}", root.display());
            } else {
                for pkg in pkgs {
                    println!(
                        "{:<24}  {:<28}  {:?}  {}",
                        pkg.manifest.id,
                        pkg.manifest.title,
                        pkg.manifest.kind,
                        pkg.root_dir.display()
                    );
                }
            }
        }
        PackageSubcommand::Inspect { dir } => {
            let pkg = load_package_dir(Path::new(&dir))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&pkg.manifest)?);
            } else {
                println!("Package ID  : {}", pkg.manifest.id);
                println!("Title       : {}", pkg.manifest.title);
                println!("Author      : {}", pkg.manifest.author);
                println!("Kind        : {:?}", pkg.manifest.kind);
                println!("Entry       : {}", pkg.manifest.entry);
                println!("Source      : {}", pkg.source.label());
                if let Some(sha) = &pkg.manifest.sha256 {
                    println!("SHA-256     : {sha}");
                }
            }
        }
        PackageSubcommand::Apply { dir, monitor } => {
            let env = send_request(
                pipe,
                Request::ApplyPackage {
                    package_dir: dir,
                    target: parse_target_monitor(&monitor),
                },
            )
            .await?;
            match env.response {
                Response::Ack { message } => println!("{message}"),
                Response::Error { code, message } => bail!("{code}: {message}"),
                _ => {}
            }
        }
        PackageSubcommand::Pack { dir, out } => {
            let bytes = pack_vesper_archive(Path::new(&dir), Path::new(&out))?;
            println!("Packed {bytes} bytes into {out}");
        }
        PackageSubcommand::Install { archive } => {
            let installed = unpack_vesper_archive(Path::new(&archive), &root)?;
            println!(
                "Installed package '{}' ({}) into {}",
                installed.manifest.title,
                installed.manifest.id,
                installed.root_dir.display()
            );
        }
    }
    Ok(())
}

async fn run_startup_command(pipe: &str, json: bool, action: StartupSubcommand) -> Result<()> {
    let status = match action {
        StartupSubcommand::Status => query_startup_status(),
        StartupSubcommand::Enable => {
            // Prefer updating through the live daemon so its tray checkmark updates immediately.
            match send_request(pipe, Request::SetStartup { enabled: true }).await {
                Ok(env) => match env.response {
                    Response::Ack { .. } => query_startup_status(),
                    Response::Error { code, message } => bail!("{code}: {message}"),
                    _ => query_startup_status(),
                },
                Err(_) => set_startup_enabled(true)?,
            }
        }
        StartupSubcommand::Disable => {
            match send_request(pipe, Request::SetStartup { enabled: false }).await {
                Ok(env) => match env.response {
                    Response::Ack { .. } => query_startup_status(),
                    Response::Error { code, message } => bail!("{code}: {message}"),
                    _ => query_startup_status(),
                },
                Err(_) => set_startup_enabled(false)?,
            }
        }
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&status)?);
    } else {
        println!(
            "Windows Startup : {}",
            if status.disabled_by_windows {
                "DISABLED IN TASK MANAGER (run `vesper-cli startup enable` to re-enable)"
            } else if status.enabled {
                "ENABLED"
            } else {
                "DISABLED"
            }
        );
        if let Some(cmd) = &status.registered_command {
            println!("Command         : {cmd}");
            println!("Matches Binary  : {}", status.matches_current_exe);
        }
    }
    Ok(())
}

async fn run_update_command(
    pipe: &str,
    json: bool,
    repo: &str,
    install: bool,
    force: bool,
) -> Result<()> {
    let client = UpdateClient::new()?;
    let res = client.check_latest(env!("CARGO_PKG_VERSION"), repo).await?;

    if !install {
        if json {
            println!("{}", serde_json::to_string_pretty(&res)?);
        } else {
            println!("Current version : v{}", res.current_version);
            println!("Latest release  : v{}", res.latest_version);
            println!("Install mode    : {}", res.install_mode);
            println!(
                "Status          : {}",
                if res.update_available {
                    "UPDATE AVAILABLE (run with --install to apply)"
                } else {
                    "Up to date"
                }
            );
            println!("Release URL     : {}", res.release_url);
            if let Some(asset) = &res.asset_name {
                println!("Selected asset  : {asset}");
            }
        }
        return Ok(());
    }

    if !res.update_available && !force {
        if json {
            println!("{}", serde_json::to_string_pretty(&res)?);
        } else {
            println!(
                "Already up to date (v{}). Pass --force to reinstall.",
                res.current_version
            );
        }
        return Ok(());
    }

    if !json {
        println!(
            "Downloading v{} ({}) from {repo}...",
            res.latest_version, res.install_mode
        );
    }

    let verified = client
        .download_and_verify(&res, &default_update_staging_dir())
        .await?;

    if !json {
        println!(
            "Verified SHA-256 ({}): {}",
            if verified.verified_against_checksums {
                "matched release checksum"
            } else {
                "computed locally"
            },
            verified.sha256
        );
    }

    // Stop running daemon so files aren't locked during MSI/NSIS or portable binary swap.
    let was_daemon_running = send_request(pipe, Request::Shutdown).await.is_ok();
    if was_daemon_running {
        tokio::time::sleep(Duration::from_millis(350)).await;
    }

    let outcome = tokio::task::spawn_blocking(move || apply_verified_update(&verified))
        .await
        .context("updater worker panicked")??;

    if matches!(outcome, UpdateApplyOutcome::PortableReplaced { .. }) && was_daemon_running {
        let _ = spawn_daemon_silent(pipe);
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
    } else {
        match outcome {
            UpdateApplyOutcome::InstallerLaunched {
                version,
                installer_path,
                mode,
            } => {
                println!(
                    "Launched {mode} installer for v{version}: {}",
                    installer_path.display()
                );
            }
            UpdateApplyOutcome::PortableReplaced {
                version,
                replaced_binaries,
            } => {
                println!(
                    "Updated portable installation to v{version} ({}).",
                    replaced_binaries.join(", ")
                );
                if was_daemon_running {
                    println!("Restarted vesper-daemon.");
                }
            }
        }
    }

    Ok(())
}

fn spawn_daemon_silent(pipe_name: &str) -> Result<()> {
    let daemon_exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("vesper-daemon.exe")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| std::path::PathBuf::from("vesper-daemon.exe"));

    let mut cmd = std::process::Command::new(&daemon_exe);
    cmd.arg("--pipe").arg(pipe_name);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn()
        .with_context(|| format!("failed to launch '{}'", daemon_exe.display()))?;
    Ok(())
}
