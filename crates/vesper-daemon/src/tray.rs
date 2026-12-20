//! Resident Windows system tray icon and global hotkey (`Ctrl+Alt+Space`) owned by
//! `vesper-daemon` on a dedicated blocking Win32 `GetMessageW` thread.
//!
//! Running the tray on its own Win32 thread ensures:
//! - 0 Hz / 0% idle CPU wakeups (blocks cleanly inside `GetMessageW`).
//! - Holding the native right-click context menu (`TrackPopupMenuEx`) never stalls
//!   live wallpaper rendering or Named Pipe IPC replies.
//! - Immediate `< 1 ms` wakeups into the daemon main loop via `SetEvent(ipc_wake)`.

use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tracing::{debug, info, warn};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{HANDLE, LPARAM, WPARAM};
use windows::Win32::System::Threading::{GetCurrentThreadId, SetEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, FindWindowW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW,
    PostThreadMessageW, TranslateMessage, WM_APP, WM_QUIT,
};
use windows::core::w;

const WM_APP_SYNC_TRAY: u32 = WM_APP + 1;
const LEFT_CLICK_DEBOUNCE: Duration = Duration::from_millis(500);

/// Commands emitted from the Windows system tray or global hotkey to the daemon main loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    OpenMainWindow,
    ToggleQuickSwitcher,
    NextWallpaper,
    TogglePause,
    ToggleMute,
    SetStartup(bool),
    QuitAll,
}

/// Compact UI state snapshot mirrored onto the dynamic tray menu and tooltip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayStateSnapshot {
    pub status_header: String,
    pub tooltip: String,
    pub paused: bool,
    pub muted: bool,
    pub startup_enabled: bool,
}

impl Default for TrayStateSnapshot {
    fn default() -> Self {
        Self {
            status_header: "Vesper Engine — Live".into(),
            tooltip: "Vesper Engine — Live Wallpaper".into(),
            paused: false,
            muted: true,
            startup_enabled: false,
        }
    }
}

/// Handle to the daemon's dedicated Win32 system tray & global hotkey thread.
pub struct DaemonTrayHandle {
    pub hotkey_label: String,
    cmd_rx: mpsc::Receiver<TrayCommand>,
    state_tx: mpsc::Sender<TrayStateSnapshot>,
    last_sent: TrayStateSnapshot,
    tray_tid: u32,
    thread: Option<JoinHandle<()>>,
}

impl DaemonTrayHandle {
    /// Start the dedicated tray & global hotkey thread.
    ///
    /// Signals `wake_event_raw` whenever a user clicks the tray icon, picks a menu item,
    /// or presses `Ctrl+Alt+Space`.
    pub fn start(initial: TrayStateSnapshot, wake_event_raw: usize) -> Option<Self> {
        let (cmd_tx, cmd_rx) = mpsc::channel::<TrayCommand>();
        let (state_tx, state_rx) = mpsc::channel::<TrayStateSnapshot>();
        let (ready_tx, ready_rx) = mpsc::channel::<(u32, String)>();
        let initial_clone = initial.clone();

        let thread = match std::thread::Builder::new()
            .name("vesper-tray".into())
            .spawn(move || {
                run_tray_thread(initial_clone, wake_event_raw, cmd_tx, state_rx, ready_tx);
            }) {
            Ok(h) => h,
            Err(err) => {
                warn!(error = %err, "failed to spawn vesper-tray thread");
                return None;
            }
        };

        let (tray_tid, hotkey_label) = ready_rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|_| (0, "Unavailable".into()));

        Some(Self {
            hotkey_label,
            cmd_rx,
            state_tx,
            last_sent: initial,
            tray_tid,
            thread: Some(thread),
        })
    }

    /// Non-blocking drain of pending tray/hotkey commands.
    pub fn try_recv(&self) -> Option<TrayCommand> {
        self.cmd_rx.try_recv().ok()
    }

    /// Update the dynamic tray menu labels, checkmarks, and tooltip when state changes.
    pub fn sync_state(&mut self, snapshot: TrayStateSnapshot) {
        if snapshot == self.last_sent {
            return;
        }
        self.last_sent = snapshot.clone();
        if self.state_tx.send(snapshot).is_ok() && self.tray_tid != 0 {
            let _ = unsafe {
                PostThreadMessageW(
                    self.tray_tid,
                    WM_APP_SYNC_TRAY,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }
}

impl Drop for DaemonTrayHandle {
    fn drop(&mut self) {
        if self.tray_tid != 0 {
            let _ = unsafe { PostThreadMessageW(self.tray_tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn signal_wake(wake_event_raw: usize) {
    if wake_event_raw != 0 {
        let _ = unsafe { SetEvent(HANDLE(wake_event_raw as *mut _)) };
    }
}

fn pause_menu_label(paused: bool) -> &'static str {
    if paused {
        "Resume Wallpaper"
    } else {
        "Pause Wallpaper"
    }
}

fn mute_menu_label(muted: bool) -> &'static str {
    if muted { "Unmute Audio" } else { "Mute Audio" }
}

fn run_tray_thread(
    initial: TrayStateSnapshot,
    wake_event_raw: usize,
    cmd_tx: mpsc::Sender<TrayCommand>,
    state_rx: mpsc::Receiver<TrayStateSnapshot>,
    ready_tx: mpsc::Sender<(u32, String)>,
) {
    let tid = unsafe { GetCurrentThreadId() };

    // Ensure the thread message queue exists before exposing `tid` to `PostThreadMessageW`.
    let mut init_msg = MSG::default();
    let _ = unsafe { PeekMessageW(&mut init_msg, None, 0, 0, PM_NOREMOVE) };

    let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space);
    let (_hotkey_manager, hotkey_switcher_id, hotkey_label) = match GlobalHotKeyManager::new() {
        Ok(mgr) => match mgr.register(hotkey) {
            Ok(()) => {
                info!("registered global hotkey Ctrl+Alt+Space for Quick Switcher HUD");
                (Some(mgr), Some(hotkey.id()), "Ctrl+Alt+Space".to_string())
            }
            Err(err) => {
                warn!(error = %err, "failed to register global hotkey Ctrl+Alt+Space");
                (Some(mgr), None, "Unavailable (in use)".to_string())
            }
        },
        Err(err) => {
            warn!(error = %err, "GlobalHotKeyManager init failed");
            (None, None, "Unavailable".to_string())
        }
    };

    let menu = Menu::new();
    let item_status = MenuItem::new(&initial.status_header, false, None);
    let item_open = MenuItem::new("Open Vesper Engine", true, None);
    let item_switcher = MenuItem::new(format!("Quick Switcher ({hotkey_label})"), true, None);
    let item_next = MenuItem::new("Next Wallpaper", true, None);
    let item_pause = MenuItem::new(pause_menu_label(initial.paused), true, None);
    let item_mute = MenuItem::new(mute_menu_label(initial.muted), true, None);
    let item_startup = CheckMenuItem::new(
        "Start with Windows",
        true,
        initial.startup_enabled,
        None,
    );
    let item_quit = MenuItem::new("Quit Vesper Engine", true, None);

    let _ = menu.append(&item_status);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&item_open);
    let _ = menu.append(&item_switcher);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&item_next);
    let _ = menu.append(&item_pause);
    let _ = menu.append(&item_mute);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&item_startup);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&item_quit);

    let tray_icon = build_tray_icon_with_logon_retry(menu, &initial.tooltip);

    let _ = ready_tx.send((tid, hotkey_label));

    let id_open = item_open.id().clone();
    let id_switcher = item_switcher.id().clone();
    let id_next = item_next.id().clone();
    let id_pause = item_pause.id().clone();
    let id_mute = item_mute.id().clone();
    let id_startup = item_startup.id().clone();
    let id_quit = item_quit.id().clone();

    let mut last_left_open: Option<Instant> = None;
    let mut msg = MSG::default();

    loop {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }

        if msg.message == WM_APP_SYNC_TRAY {
            let mut latest = None;
            while let Ok(snap) = state_rx.try_recv() {
                latest = Some(snap);
            }
            if let Some(snap) = latest {
                item_status.set_text(&snap.status_header);
                item_pause.set_text(pause_menu_label(snap.paused));
                item_mute.set_text(mute_menu_label(snap.muted));
                item_startup.set_checked(snap.startup_enabled);
                if let Some(tray) = &tray_icon {
                    let _ = tray.set_tooltip(Some(&snap.tooltip));
                }
            }
            continue;
        }

        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Drain menu item selections dispatched synchronously by tray-icon's WndProc.
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            let cmd = if ev.id == id_open {
                TrayCommand::OpenMainWindow
            } else if ev.id == id_switcher {
                TrayCommand::ToggleQuickSwitcher
            } else if ev.id == id_next {
                TrayCommand::NextWallpaper
            } else if ev.id == id_pause {
                TrayCommand::TogglePause
            } else if ev.id == id_mute {
                TrayCommand::ToggleMute
            } else if ev.id == id_startup {
                TrayCommand::SetStartup(item_startup.is_checked())
            } else if ev.id == id_quit {
                TrayCommand::QuitAll
            } else {
                continue;
            };
            let _ = cmd_tx.send(cmd);
            signal_wake(wake_event_raw);
        }

        // Drain tray icon mouse events with left-click / double-click deduplication.
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            match ev {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => {
                    let should_fire = last_left_open
                        .is_none_or(|prev| prev.elapsed() >= LEFT_CLICK_DEBOUNCE);
                    if should_fire {
                        last_left_open = Some(Instant::now());
                        let _ = cmd_tx.send(TrayCommand::OpenMainWindow);
                        signal_wake(wake_event_raw);
                    }
                }
                TrayIconEvent::Click {
                    button: MouseButton::Middle,
                    button_state: MouseButtonState::Up,
                    ..
                } => {
                    let _ = cmd_tx.send(TrayCommand::TogglePause);
                    signal_wake(wake_event_raw);
                }
                _ => {}
            }
        }

        // Drain Ctrl+Alt+Space global hotkey events.
        if let Some(target_id) = hotkey_switcher_id {
            while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
                if ev.state == HotKeyState::Pressed && ev.id == target_id {
                    let _ = cmd_tx.send(TrayCommand::ToggleQuickSwitcher);
                    signal_wake(wake_event_raw);
                }
            }
        }
    }

    // Explicitly drop tray icon and hotkey manager on their owning Win32 thread.
    drop(tray_icon);
    debug!("vesper-tray thread exited cleanly");
}

fn build_tray_icon_with_logon_retry(menu: Menu, tooltip: &str) -> Option<TrayIcon> {
    let icon = match generate_vesper_tray_icon() {
        Ok(icon) => icon,
        Err(err) => {
            warn!(error = %err, "failed to build tray icon bitmap");
            return None;
        }
    };

    // During early Windows logon, Explorer's taskbar (`Shell_TrayWnd`) may not exist yet.
    for attempt in 1..=10u32 {
        let shell_ready = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
        if shell_ready {
            if attempt > 1 {
                info!(attempt, "Windows Shell_TrayWnd ready after logon wait");
            }
            break;
        }
        debug!(attempt, "waiting for Shell_TrayWnd before creating tray icon");
        std::thread::sleep(Duration::from_millis(500));
    }

    match TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(tooltip)
        .with_icon(icon)
        .build()
    {
        Ok(tray) => {
            info!("initialized Windows system tray icon");
            Some(tray)
        }
        Err(err) => {
            warn!(error = %err, "failed to create system tray icon");
            None
        }
    }
}

/// Generate a crisp 32×32 RGBA twilight-aurora emblem for the Windows notification area.
pub fn generate_vesper_tray_icon() -> Result<Icon, tray_icon::BadIcon> {
    const SIZE: u32 = 32;
    let rgba = vesper_host::generate_vesper_icon_rgba(SIZE);
    Icon::from_rgba(rgba, SIZE, SIZE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_32x32_tray_icon() {
        assert!(generate_vesper_tray_icon().is_ok());
    }
}
