use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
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

/// Shareable IDs used by the `iced` subscription to translate tray/hotkey events into [`ShellAction`]s.
#[derive(Debug, Clone)]
pub struct ShellHandles {
    pub menu_open: MenuId,
    pub menu_switcher: MenuId,
    pub menu_next: MenuId,
    pub menu_pause: MenuId,
    pub menu_stop_daemon: MenuId,
    pub menu_quit: MenuId,
    pub hotkey_switcher_id: Option<u32>,
    pub hotkey_label: String,
}

impl ShellHandles {
    /// Drain all pending tray icon, tray menu, and global hotkey events without blocking.
    pub fn drain_actions(&self) -> Vec<ShellAction> {
        let mut actions = Vec::new();

        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == self.menu_open {
                actions.push(ShellAction::OpenMainWindow);
            } else if ev.id == self.menu_switcher {
                actions.push(ShellAction::ToggleQuickSwitcher);
            } else if ev.id == self.menu_next {
                actions.push(ShellAction::NextWallpaper);
            } else if ev.id == self.menu_pause {
                actions.push(ShellAction::TogglePause);
            } else if ev.id == self.menu_stop_daemon {
                actions.push(ShellAction::StopDaemon);
            } else if ev.id == self.menu_quit {
                actions.push(ShellAction::QuitUi);
            }
        }

        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            match ev {
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => actions.push(ShellAction::OpenMainWindow),
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } => actions.push(ShellAction::ToggleQuickSwitcher),
                _ => {}
            }
        }

        while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
            if ev.state == HotKeyState::Pressed && self.hotkey_switcher_id == Some(ev.id) {
                actions.push(ShellAction::ToggleQuickSwitcher);
            }
        }

        actions
    }
}

/// Owns the Windows `TrayIcon` and `GlobalHotKeyManager` on the main Win32 UI thread.
///
/// Must stay alive for the duration of `iced::daemon::run()`.
pub struct TrayAndHotkeyGuard {
    _tray_icon: Option<TrayIcon>,
    _hotkey_manager: Option<GlobalHotKeyManager>,
    pub handles: ShellHandles,
}

impl TrayAndHotkeyGuard {
    /// Initialize the Windows system tray icon and register the global Quick Switcher hotkey
    /// (`Ctrl+Alt+Space`). Failures are logged gracefully so the UI still launches cleanly.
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
                .with_tooltip("Vesper Engine — Live Wallpaper")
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

        Self {
            _tray_icon: tray_icon,
            _hotkey_manager: hotkey_manager,
            handles: ShellHandles {
                menu_open: item_open.id().clone(),
                menu_switcher: item_switcher.id().clone(),
                menu_next: item_next.id().clone(),
                menu_pause: item_pause.id().clone(),
                menu_stop_daemon: item_stop_daemon.id().clone(),
                menu_quit: item_quit.id().clone(),
                hotkey_switcher_id,
                hotkey_label,
            },
        }
    }
}

/// Generate a crisp 32×32 RGBA twilight-aurora emblem for the Windows notification area.
fn generate_vesper_tray_icon() -> Result<Icon, tray_icon::BadIcon> {
    const SIZE: u32 = 32;
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    let center = (SIZE as f32 - 1.0) * 0.5;
    let outer_r = 14.5_f32;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = ((y * SIZE + x) * 4) as usize;

            if dist <= outer_r {
                let edge_aa = (outer_r - dist).clamp(0.0, 1.0);
                let t = (x as f32 + y as f32) / ((SIZE * 2) as f32);

                // Midnight indigo disc with emerald-to-violet aurora crescent highlight
                let mut r = 24.0 + t * 54.0;
                let mut g = 22.0 + (1.0 - t) * 45.0;
                let mut b = 68.0 + t * 110.0;

                // Stylized V / aurora ribbon inside the orb
                let v_dist = ((dx.abs() * 1.15 - (dy + 4.5)).abs()).min(99.0);
                if dy > -7.0 && dy < 9.0 && v_dist < 2.6 {
                    let glow = 1.0 - (v_dist / 2.6);
                    r = r * (1.0 - glow) + 38.0 * glow;
                    g = g * (1.0 - glow) + 235.0 * glow;
                    b = b * (1.0 - glow) + 195.0 * glow;
                }

                rgba[idx] = r.clamp(0.0, 255.0) as u8;
                rgba[idx + 1] = g.clamp(0.0, 255.0) as u8;
                rgba[idx + 2] = b.clamp(0.0, 255.0) as u8;
                rgba[idx + 3] = (edge_aa * 255.0) as u8;
            }
        }
    }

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
