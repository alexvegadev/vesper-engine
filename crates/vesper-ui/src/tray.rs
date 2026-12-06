use std::sync::{Arc, Mutex};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use iced::futures::SinkExt;
use iced::{Subscription, stream};
use tokio::sync::mpsc;
use tracing::{info, warn};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// Events dispatched from the Windows system tray and global hotkey into the `iced` UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellAction {
    OpenMainWindow,
    ToggleQuickSwitcher,
    NextWallpaper,
    TogglePause,
    StopDaemon,
    QuitUi,
}

/// Shareable event-driven receiver handle for `iced::Subscription`.
///
/// Unlike timer polling (`time::every(60ms)`), this wakes the `iced` runtime **only** when
/// an actual system tray click, tray menu item, or `Ctrl+Alt+Space` global hotkey occurs —
/// eliminating continuous background UI redraws when idle.
#[derive(Clone)]
pub struct ShellEventBridge {
    pub hotkey_label: String,
    rx: Arc<Mutex<Option<mpsc::UnboundedReceiver<ShellAction>>>>,
}

impl ShellEventBridge {
    /// Declarative `iced` subscription that awaits shell actions with zero idle polling.
    pub fn subscription(&self) -> Subscription<ShellAction> {
        let rx_slot = self.rx.clone();
        Subscription::run_with_id(
            "vesper-shell-event-bridge",
            stream::channel(16, move |mut output| async move {
                let rx_opt = rx_slot.lock().ok().and_then(|mut g| g.take());
                let Some(mut rx) = rx_opt else {
                    std::future::pending::<()>().await;
                    return;
                };
                while let Some(action) = rx.recv().await {
                    let _ = output.send(action).await;
                }
                std::future::pending::<()>().await;
            }),
        )
    }
}

/// Owns the Windows `TrayIcon` and `GlobalHotKeyManager` on the main Win32 UI thread.
///
/// Must stay alive for the duration of `iced::daemon::run()`.
pub struct TrayAndHotkeyGuard {
    _tray_icon: Option<TrayIcon>,
    _hotkey_manager: Option<GlobalHotKeyManager>,
    pub bridge: ShellEventBridge,
}

impl TrayAndHotkeyGuard {
    /// Initialize the Windows system tray icon, register `Ctrl+Alt+Space`, and wire
    /// event-driven listeners into a Tokio unbounded channel consumed by `iced`.
    pub fn init() -> Self {
        let menu = Menu::new();
        let item_open = MenuItem::new("Open Vesper Engine", true, None);
        let item_switcher = MenuItem::new("Quick Switcher (Ctrl+Alt+Space)", true, None);
        let item_next = MenuItem::new("Next Wallpaper", true, None);
        let item_pause = MenuItem::new("Pause / Resume", true, None);
        let item_stop_daemon = MenuItem::new("Stop Background Daemon", true, None);
        let item_quit = MenuItem::new("Quit Vesper UI", true, None);

        let _ = menu.append(&item_open);
        let _ = menu.append(&item_switcher);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_next);
        let _ = menu.append(&item_pause);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_stop_daemon);
        let _ = menu.append(&item_quit);

        let tray_icon = match generate_vesper_tray_icon() {
            Ok(icon) => match TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("Vesper Engine - Live Wallpaper")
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
            },
            Err(err) => {
                warn!(error = %err, "failed to build tray icon bitmap");
                None
            }
        };

        let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space);
        let (hotkey_manager, hotkey_switcher_id, hotkey_label) = match GlobalHotKeyManager::new() {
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

        let (tx, rx) = mpsc::unbounded_channel::<ShellAction>();

        // Event-driven listeners: block natively on OS/channel events and ONLY emit
        // when the user clicks the tray icon, chooses a menu item, or presses the hotkey.
        spawn_menu_listener(
            tx.clone(),
            item_open.id().clone(),
            item_switcher.id().clone(),
            item_next.id().clone(),
            item_pause.id().clone(),
            item_stop_daemon.id().clone(),
            item_quit.id().clone(),
        );
        spawn_tray_click_listener(tx.clone());
        if let Some(hotkey_id) = hotkey_switcher_id {
            spawn_hotkey_listener(tx, hotkey_id);
        }

        Self {
            _tray_icon: tray_icon,
            _hotkey_manager: hotkey_manager,
            bridge: ShellEventBridge {
                hotkey_label,
                rx: Arc::new(Mutex::new(Some(rx))),
            },
        }
    }
}

fn spawn_menu_listener(
    tx: mpsc::UnboundedSender<ShellAction>,
    menu_open: MenuId,
    menu_switcher: MenuId,
    menu_next: MenuId,
    menu_pause: MenuId,
    menu_stop_daemon: MenuId,
    menu_quit: MenuId,
) {
    let _ = std::thread::Builder::new()
        .name("vesper-tray-menu-rx".into())
        .spawn(move || {
            let receiver = MenuEvent::receiver();
            while let Ok(ev) = receiver.recv() {
                let action = if ev.id == menu_open {
                    ShellAction::OpenMainWindow
                } else if ev.id == menu_switcher {
                    ShellAction::ToggleQuickSwitcher
                } else if ev.id == menu_next {
                    ShellAction::NextWallpaper
                } else if ev.id == menu_pause {
                    ShellAction::TogglePause
                } else if ev.id == menu_stop_daemon {
                    ShellAction::StopDaemon
                } else if ev.id == menu_quit {
                    ShellAction::QuitUi
                } else {
                    continue;
                };
                if tx.send(action).is_err() {
                    break;
                }
            }
        });
}

fn spawn_tray_click_listener(tx: mpsc::UnboundedSender<ShellAction>) {
    let _ = std::thread::Builder::new()
        .name("vesper-tray-click-rx".into())
        .spawn(move || {
            let receiver = TrayIconEvent::receiver();
            while let Ok(ev) = receiver.recv() {
                let action = match ev {
                    TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    } => ShellAction::OpenMainWindow,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } => ShellAction::ToggleQuickSwitcher,
                    _ => continue,
                };
                if tx.send(action).is_err() {
                    break;
                }
            }
        });
}

fn spawn_hotkey_listener(tx: mpsc::UnboundedSender<ShellAction>, switcher_id: u32) {
    let _ = std::thread::Builder::new()
        .name("vesper-hotkey-rx".into())
        .spawn(move || {
            let receiver = GlobalHotKeyEvent::receiver();
            while let Ok(ev) = receiver.recv() {
                if ev.state == HotKeyState::Pressed
                    && ev.id == switcher_id
                    && tx.send(ShellAction::ToggleQuickSwitcher).is_err()
                {
                    break;
                }
            }
        });
}

/// Generate a crisp 32×32 RGBA twilight-aurora emblem for the Windows notification area.
fn generate_vesper_tray_icon() -> Result<Icon, tray_icon::BadIcon> {
    const SIZE: u32 = 32;
    let rgba = crate::app_icon::generate_vesper_icon_rgba(SIZE);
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
