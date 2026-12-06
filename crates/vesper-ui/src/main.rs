#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod app_icon;
mod ipc_client;
mod library;
mod monitor_cursor;
mod screens;
mod style;
mod thumbs;
mod tray;
mod widgets;
mod win32_chrome;

use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;
use iced::daemon;
use tracing_subscriber::EnvFilter;
use vesper_protocol::DEFAULT_PIPE_NAME;

use crate::app::VesperApp;
use crate::tray::TrayAndHotkeyGuard;

static RESTART_AFTER_EXIT: AtomicBool = AtomicBool::new(false);

/// Mark `vesper-ui` to relaunch into the newly replaced executable immediately after
/// `iced::daemon` exits and the system tray/global hotkey guard is cleanly dropped.
pub fn request_restart_after_exit() {
    RESTART_AFTER_EXIT.store(true, Ordering::SeqCst);
}

#[derive(Debug, Clone, Parser)]
#[command(
    name = "vesper-ui",
    version,
    about = "Vesper Engine native control center, system tray, and Quick Switcher HUD"
)]
pub struct UiArgs {
    /// Named Pipe name of the target `vesper-daemon` instance.
    #[arg(long, default_value = DEFAULT_PIPE_NAME)]
    pub pipe: String,

    /// Start minimized to the Windows system tray (no initial window).
    #[arg(long)]
    pub tray: bool,

    /// Open the floating Quick Switcher HUD immediately on startup.
    #[arg(long)]
    pub hud: bool,

    /// Disable system tray icon and global hotkey registration (useful for automated tests).
    #[arg(long)]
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

    // Initialize Windows system tray icon & global hotkey on the main UI thread before
    // entering iced/winit's Win32 message loop so WM_HOTKEY and tray notifications fire.
    let tray_guard = if args.no_tray {
        None
    } else {
        Some(TrayAndHotkeyGuard::init())
    };
    let shell_bridge = tray_guard.as_ref().map(|g| g.bridge.clone());

    daemon(VesperApp::title, VesperApp::update, VesperApp::view)
        .default_font(crate::style::UI_FONT)
        .subscription(VesperApp::subscription)
        .theme(VesperApp::theme)
        .style(VesperApp::style)
        .run_with(move || VesperApp::new(args, shell_bridge))?;

    drop(tray_guard);
    if RESTART_AFTER_EXIT.load(Ordering::SeqCst) {
        vesper_catalog::restart_current_process()?;
    }
    Ok(())
}
