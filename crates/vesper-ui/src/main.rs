#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod ipc_client;
mod library;
mod monitor_cursor;
mod screens;
mod single_instance;
mod style;
mod thumbs;
mod widgets;
mod win32_chrome;

use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;
use iced::daemon;
use tracing_subscriber::EnvFilter;
use vesper_protocol::{DEFAULT_PIPE_NAME, UiActivationCommand};

use crate::app::VesperApp;
use crate::single_instance::UiInstanceGuard;

static RESTART_AFTER_EXIT: AtomicBool = AtomicBool::new(false);

/// Mark `vesper-ui` to relaunch into the newly replaced executable immediately after
/// `iced::daemon` exits and the single-instance mutex is cleanly dropped.
pub fn request_restart_after_exit() {
    RESTART_AFTER_EXIT.store(true, Ordering::SeqCst);
}

#[derive(Debug, Clone, Parser)]
#[command(
    name = "vesper-ui",
    version,
    about = "Vesper Engine native control center and Quick Switcher HUD"
)]
pub struct UiArgs {
    /// Named Pipe name of the target `vesper-daemon` instance.
    #[arg(long, default_value = DEFAULT_PIPE_NAME)]
    pub pipe: String,

    /// Open the floating Quick Switcher HUD immediately on startup.
    #[arg(long)]
    pub hud: bool,

    /// Do not automatically start `vesper-daemon` if it is offline on startup.
    #[arg(long)]
    pub no_auto_daemon: bool,

    /// Deprecated compatibility flag: the system tray now lives in `vesper-daemon`.
    /// Ensures `vesper-daemon` is running and exits immediately without opening a window.
    #[arg(long, hide = true)]
    pub tray: bool,

    /// Deprecated compatibility flag (no-op; system tray is owned by `vesper-daemon`).
    #[arg(long, hide = true)]
    pub no_tray: bool,
}

fn main() -> anyhow::Result<()> {
    // iced 0.13 bundles wgpu 0.19, whose DX12 backend hits D3D12 subresource barrier
    // errors on some Windows 11 / AMD drivers. Default to Vulkan unless the user overrides it.
    if std::env::var_os("WGPU_BACKEND").is_none() {
        // SAFETY: Called single-threaded at the start of main() before spawning any threads.
        unsafe {
            std::env::set_var("WGPU_BACKEND", "vulkan");
        }
    }

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            EnvFilter::new("info,iced_winit=warn,iced_wgpu=warn,iced_tiny_skia=warn,wgpu_core=warn,wgpu_hal=warn,naga=warn")
        }))
        .init();

    let args = UiArgs::parse();

    // Legacy v0.1.2 compatibility: `vesper-ui --tray` now delegates to `vesper-daemon`
    // (which owns the system tray and hotkey) and exits immediately with zero idle RAM.
    if args.tray {
        if !ipc_client::is_daemon_running(&args.pipe) {
            let _ = ipc_client::spawn_daemon_process(&args.pipe);
        }
        return Ok(());
    }

    let activation_cmd = if args.hud {
        UiActivationCommand::ToggleHud
    } else {
        UiActivationCommand::OpenMain
    };

    let Some(instance_guard) = UiInstanceGuard::acquire_or_notify(&args.pipe, activation_cmd)?
    else {
        return Ok(());
    };

    daemon(VesperApp::title, VesperApp::update, VesperApp::view)
        .default_font(crate::style::UI_FONT)
        .antialiasing(true)
        .subscription(VesperApp::subscription)
        .theme(VesperApp::theme)
        .style(VesperApp::style)
        .run_with(move || VesperApp::new(args))?;

    drop(instance_guard);
    if RESTART_AFTER_EXIT.load(Ordering::SeqCst) {
        vesper_catalog::restart_current_process()?;
    }
    Ok(())
}
