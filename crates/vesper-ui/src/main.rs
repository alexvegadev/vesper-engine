mod ipc_client;
mod library;
mod monitor_cursor;
mod theme;
mod tray;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use iced::keyboard::key::Named;
use iced::widget::{
    Column, Row, Space, button, checkbox, column, container, horizontal_rule, row, scrollable,
    slider, text, text_input,
};
use iced::{Alignment, Color, Element, Length, Padding, Size, Subscription, Task, Theme, daemon, keyboard, time, window};
use tracing::info;
use tracing_subscriber::EnvFilter;
use vesper_protocol::{
    BatteryPolicy, DEFAULT_PIPE_NAME, DaemonStatus, MonitorId, PauseReason, Request, Response,
    TargetMonitor, VideoFit, WallpaperSource,
};

use crate::ipc_client::{send_request, spawn_daemon_process};
use crate::library::{LibraryFilter, LibraryItem, LocalLibrary, VIDEO_EXTENSIONS};
use crate::monitor_cursor::active_cursor_monitor;
use crate::tray::{ShellAction, ShellHandles, TrayAndHotkeyGuard};

const HUD_WIDTH: f32 = 640.0;
const HUD_HEIGHT: f32 = 430.0;

#[derive(Debug, Clone, Parser)]
#[command(
    name = "vesper-ui",
    version,
    about = "Vesper Engine native control center, system tray, and Quick Switcher HUD"
)]
struct UiArgs {
    /// Named Pipe name of the target `vesper-daemon` instance.
    #[arg(long, default_value = DEFAULT_PIPE_NAME)]
    pipe: String,

    /// Start minimized to the Windows system tray (no initial window).
    #[arg(long)]
    tray: bool,

    /// Open the floating Quick Switcher HUD immediately on startup.
    #[arg(long)]
    hud: bool,

    /// Disable system tray icon and global hotkey registration (useful for automated tests).
    #[arg(long)]
    no_tray: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowKind {
    Main,
    QuickSwitcherHud,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Library,
    Favorites,
    Monitors,
    Settings,
}

#[derive(Debug, Clone)]
enum Message {
    WindowOpened(window::Id, WindowKind),
    WindowCloseRequested(window::Id),
    WindowEvent(window::Id, window::Event),
    PollShellEvents,
    RefreshStatus,
    StatusReceived(Result<Response, String>),
    CommandFinished(Result<Response, String>),
    SelectTab(NavTab),
    SearchChanged(String),
    FilterChanged(LibraryFilter),
    SelectTargetMonitor(TargetMonitor),
    ApplyItem(String),
    ToggleFavorite(String),
    RemoveItem(String),
    PickVideoFile,
    VideoFilesPicked(Vec<PathBuf>),
    PickVideoFolder,
    VideoFolderPicked(Option<PathBuf>),
    TogglePause,
    NextWallpaper,
    StartDaemon,
    StopDaemon,
    FpsChanged(u32),
    VolumeChanged(u8),
    ToggleMute,
    SetVideoFit(VideoFit),
    TogglePauseOnFullscreen(bool),
    TogglePauseOnQunsBusy(bool),
    TogglePauseOnSessionLock(bool),
    SetBatteryPolicy(BatteryPolicy),
    // Quick Switcher HUD messages
    HudQueryChanged(String),
    HudSelectIndex(usize),
    HudApplySelected,
    HudToggleTargetScope,
    HudKeyPressed(keyboard::Key),
    OpenMainWindow,
    ToggleHud,
    QuitAll,
}

fn hud_input_id() -> text_input::Id {
    text_input::Id::new("vesper-hud-search")
}

struct VesperApp {
    pipe_name: String,
    shell_handles: Option<ShellHandles>,
    windows: BTreeMap<window::Id, WindowKind>,
    library: LocalLibrary,
    status: Option<DaemonStatus>,
    last_message: String,
    daemon_online: bool,

    // Main window UI state
    active_tab: NavTab,
    search_query: String,
    filter: LibraryFilter,
    selected_target: TargetMonitor,
    video_fit: VideoFit,
    fps_slider: u32,
    volume_slider: u8,

    // Quick Switcher HUD state
    hud_query: String,
    hud_selected: usize,
    hud_cursor_monitor: Option<MonitorId>,
    hud_target_all: bool,
}

impl VesperApp {
    fn new(args: UiArgs, shell_handles: Option<ShellHandles>) -> (Self, Task<Message>) {
        let library = LocalLibrary::load();
        let mut app = Self {
            pipe_name: args.pipe,
            shell_handles,
            windows: BTreeMap::new(),
            library,
            status: None,
            last_message: "Connecting to vesper-daemon...".into(),
            daemon_online: false,
            active_tab: NavTab::Library,
            search_query: String::new(),
            filter: LibraryFilter::All,
            selected_target: TargetMonitor::All,
            video_fit: VideoFit::Cover,
            fps_slider: 60,
            volume_slider: 50,
            hud_query: String::new(),
            hud_selected: 0,
            hud_cursor_monitor: None,
            hud_target_all: false,
        };

        let mut tasks = vec![app.fetch_status_task()];

        if args.hud {
            tasks.push(app.open_hud_task());
        } else if !args.tray {
            tasks.push(app.open_main_window_task());
        }

        (app, Task::batch(tasks))
    }

    fn title(&self, window_id: window::Id) -> String {
        match self.windows.get(&window_id) {
            Some(WindowKind::QuickSwitcherHud) => "Vesper Quick Switcher".into(),
            _ => "Vesper Engine".into(),
        }
    }

    fn theme(&self, _window_id: window::Id) -> Theme {
        theme::app_theme()
    }

    fn style(&self, theme: &Theme) -> daemon::Appearance {
        // Keep daemon surface clear so borderless Quick Switcher HUD renders rounded corners cleanly.
        let _ = theme;
        daemon::Appearance {
            background_color: Color::TRANSPARENT,
            text_color: theme::TEXT_PRIMARY,
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            window::close_requests().map(Message::WindowCloseRequested),
            window::events().map(|(id, event)| Message::WindowEvent(id, event)),
            time::every(Duration::from_secs(2)).map(|_| Message::RefreshStatus),
        ];

        if self.shell_handles.is_some() {
            subs.push(time::every(Duration::from_millis(60)).map(|_| Message::PollShellEvents));
        }

        if self.hud_window_id().is_some() {
            subs.push(keyboard::on_key_press(|key, _mods| Some(Message::HudKeyPressed(key))));
        }

        Subscription::batch(subs)
    }

    fn main_window_id(&self) -> Option<window::Id> {
        self.windows
            .iter()
            .find_map(|(id, kind)| (*kind == WindowKind::Main).then_some(*id))
    }

    fn hud_window_id(&self) -> Option<window::Id> {
        self.windows
            .iter()
            .find_map(|(id, kind)| (*kind == WindowKind::QuickSwitcherHud).then_some(*id))
    }

    fn open_main_window_task(&mut self) -> Task<Message> {
        if let Some(id) = self.main_window_id() {
            return window::gain_focus(id);
        }

        let (id, open_task) = window::open(window::Settings {
            size: Size::new(1060.0, 700.0),
            min_size: Some(Size::new(820.0, 560.0)),
            position: window::Position::Centered,
            decorations: true,
            transparent: false,
            resizable: true,
            exit_on_close_request: false,
            ..Default::default()
        });
        self.windows.insert(id, WindowKind::Main);
        open_task.map(move |wid| Message::WindowOpened(wid, WindowKind::Main))
    }

    fn open_hud_task(&mut self) -> Task<Message> {
        if let Some(id) = self.hud_window_id() {
            return Task::batch([window::gain_focus(id), text_input::focus(hud_input_id())]);
        }

        let cursor_mon = active_cursor_monitor();
        let position = match &cursor_mon {
            Some(mon) => {
                self.hud_cursor_monitor = Some(mon.monitor_id.clone());
                window::Position::Specific(mon.centered_hud_position(HUD_WIDTH, HUD_HEIGHT))
            }
            None => {
                self.hud_cursor_monitor = None;
                window::Position::Centered
            }
        };
        self.hud_query.clear();
        self.hud_selected = 0;

        let (id, open_task) = window::open(window::Settings {
            size: Size::new(HUD_WIDTH, HUD_HEIGHT),
            position,
            decorations: false,
            transparent: true,
            resizable: false,
            level: window::Level::AlwaysOnTop,
            exit_on_close_request: false,
            ..Default::default()
        });
        self.windows.insert(id, WindowKind::QuickSwitcherHud);
        Task::batch([
            open_task.map(move |wid| Message::WindowOpened(wid, WindowKind::QuickSwitcherHud)),
            text_input::focus(hud_input_id()),
        ])
    }

    fn close_hud_task(&mut self) -> Task<Message> {
        if let Some(id) = self.hud_window_id() {
            self.windows.remove(&id);
            return window::close(id);
        }
        Task::none()
    }

    fn fetch_status_task(&self) -> Task<Message> {
        let pipe = self.pipe_name.clone();
        Task::perform(send_request(pipe, Request::Status), Message::StatusReceived)
    }

    fn send_command_task(&self, request: Request) -> Task<Message> {
        let pipe = self.pipe_name.clone();
        Task::perform(send_request(pipe, request), Message::CommandFinished)
    }

    fn apply_item_task(&self, item: &LibraryItem, target: TargetMonitor) -> Task<Message> {
        let req = match &item.source {
            WallpaperSource::Shader { id } => Request::ApplyShader {
                shader_id: id.clone(),
                target,
            },
            WallpaperSource::Video { path, muted, .. } => Request::ApplyVideo {
                path: path.clone(),
                target,
                fit: self.video_fit,
                muted: *muted,
            },
        };
        self.send_command_task(req)
    }

    fn hud_items(&self) -> Vec<&LibraryItem> {
        self.library.filtered(LibraryFilter::All, &self.hud_query, true)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowOpened(id, kind) => {
                self.windows.insert(id, kind);
                if kind == WindowKind::QuickSwitcherHud {
                    return Task::batch([window::gain_focus(id), text_input::focus(hud_input_id())]);
                }
                Task::none()
            }
            Message::WindowCloseRequested(id) => {
                let kind = self.windows.remove(&id);
                // If tray is disabled (e.g. --no-tray), closing the last window exits the app cleanly.
                if self.shell_handles.is_none() && self.windows.is_empty() {
                    return iced::exit();
                }
                if kind == Some(WindowKind::Main) {
                    info!("main window hidden to system tray");
                }
                window::close(id)
            }
            Message::WindowEvent(id, window::Event::Unfocused) => {
                if self.windows.get(&id) == Some(&WindowKind::QuickSwitcherHud) {
                    return self.close_hud_task();
                }
                Task::none()
            }
            Message::WindowEvent(_, _) => Task::none(),
            Message::PollShellEvents => {
                let actions = self
                    .shell_handles
                    .as_ref()
                    .map(ShellHandles::drain_actions)
                    .unwrap_or_default();
                let mut tasks = Vec::new();
                for action in actions {
                    match action {
                        ShellAction::OpenMainWindow => tasks.push(self.open_main_window_task()),
                        ShellAction::ToggleQuickSwitcher => {
                            if self.hud_window_id().is_some() {
                                tasks.push(self.close_hud_task());
                            } else {
                                tasks.push(self.open_hud_task());
                            }
                        }
                        ShellAction::NextWallpaper => {
                            tasks.push(self.send_command_task(Request::Next {
                                target: TargetMonitor::All,
                            }));
                        }
                        ShellAction::TogglePause => {
                            let is_paused = self.status.as_ref().is_some_and(|s| s.paused);
                            let req = if is_paused {
                                Request::Resume {
                                    reason: PauseReason::Manual,
                                }
                            } else {
                                Request::Pause {
                                    reason: PauseReason::Manual,
                                }
                            };
                            tasks.push(self.send_command_task(req));
                        }
                        ShellAction::StopDaemon => {
                            tasks.push(self.send_command_task(Request::Shutdown));
                        }
                        ShellAction::QuitUi => {
                            return iced::exit();
                        }
                    }
                }
                Task::batch(tasks)
            }
            Message::RefreshStatus => self.fetch_status_task(),
            Message::StatusReceived(result) => {
                match result {
                    Ok(Response::Status(status)) => {
                        self.daemon_online = true;
                        self.fps_slider = status.target_fps;
                        self.volume_slider = (status.volume * 100.0).round() as u8;
                        self.status = Some(status);
                    }
                    Ok(_) => {}
                    Err(err) => {
                        self.daemon_online = false;
                        self.last_message = err;
                    }
                }
                Task::none()
            }
            Message::CommandFinished(result) => {
                match result {
                    Ok(Response::Ack { message }) => {
                        self.last_message = message;
                        self.daemon_online = true;
                    }
                    Ok(_) => {}
                    Err(err) => {
                        self.last_message = format!("Error: {err}");
                    }
                }
                self.fetch_status_task()
            }
            Message::SelectTab(tab) => {
                self.active_tab = tab;
                Task::none()
            }
            Message::SearchChanged(q) => {
                self.search_query = q;
                Task::none()
            }
            Message::FilterChanged(f) => {
                self.filter = f;
                Task::none()
            }
            Message::SelectTargetMonitor(target) => {
                self.selected_target = target;
                Task::none()
            }
            Message::ApplyItem(id) => {
                if let Some(item) = self.library.items.iter().find(|i| i.id == id).cloned() {
                    self.last_message = format!("Applying '{}'...", item.title);
                    return self.apply_item_task(&item, self.selected_target.clone());
                }
                Task::none()
            }
            Message::ToggleFavorite(id) => {
                if let Some(fav) = self.library.toggle_favorite(&id) {
                    self.library.save();
                    self.last_message = if fav {
                        "Added to favorites".into()
                    } else {
                        "Removed from favorites".into()
                    };
                }
                Task::none()
            }
            Message::RemoveItem(id) => {
                if self.library.remove_item(&id) {
                    self.library.save();
                    self.last_message = "Removed wallpaper from library".into();
                }
                Task::none()
            }
            Message::PickVideoFile => Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .set_title("Add Local Video Wallpaper(s)")
                        .add_filter("Video Wallpapers", VIDEO_EXTENSIONS)
                        .pick_files()
                        .await
                        .map(|files| files.into_iter().map(|f| f.path().to_path_buf()).collect())
                        .unwrap_or_default()
                },
                Message::VideoFilesPicked,
            ),
            Message::VideoFilesPicked(paths) => {
                let mut added = 0;
                for path in paths {
                    if self.library.add_video_file(&path, self.video_fit).is_some() {
                        added += 1;
                    }
                }
                if added > 0 {
                    self.library.save();
                    self.last_message = format!("Added {added} video(s) to library");
                }
                Task::none()
            }
            Message::PickVideoFolder => Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .set_title("Scan Folder for Video Wallpapers")
                        .pick_folder()
                        .await
                        .map(|h| h.path().to_path_buf())
                },
                Message::VideoFolderPicked,
            ),
            Message::VideoFolderPicked(folder) => {
                if let Some(dir) = folder {
                    let count = self.library.scan_folder(&dir, self.video_fit);
                    if count > 0 {
                        self.library.save();
                        self.last_message =
                            format!("Imported {count} video(s) from {}", dir.display());
                    } else {
                        self.last_message =
                            format!("No new videos found in {}", dir.display());
                    }
                }
                Task::none()
            }
            Message::TogglePause => {
                let is_paused = self.status.as_ref().is_some_and(|s| s.paused);
                let req = if is_paused {
                    Request::Resume {
                        reason: PauseReason::Manual,
                    }
                } else {
                    Request::Pause {
                        reason: PauseReason::Manual,
                    }
                };
                self.send_command_task(req)
            }
            Message::NextWallpaper => self.send_command_task(Request::Next {
                target: self.selected_target.clone(),
            }),
            Message::StartDaemon => {
                match spawn_daemon_process(&self.pipe_name) {
                    Ok(()) => self.last_message = "Starting vesper-daemon...".into(),
                    Err(err) => self.last_message = err,
                }
                self.fetch_status_task()
            }
            Message::StopDaemon => self.send_command_task(Request::Shutdown),
            Message::FpsChanged(fps) => {
                self.fps_slider = fps;
                self.send_command_task(Request::SetFps { fps })
            }
            Message::VolumeChanged(pct) => {
                self.volume_slider = pct;
                self.send_command_task(Request::SetVolume {
                    volume: pct as f32 / 100.0,
                })
            }
            Message::ToggleMute => {
                let currently_muted = self.status.as_ref().map(|s| s.muted).unwrap_or(true);
                self.send_command_task(Request::SetMuted {
                    muted: !currently_muted,
                })
            }
            Message::SetVideoFit(fit) => {
                self.video_fit = fit;
                self.last_message = format!("Default video fit set to {fit}");
                Task::none()
            }
            Message::TogglePauseOnFullscreen(enabled) => {
                self.send_command_task(Request::SetWatcherPolicy {
                    pause_on_fullscreen: Some(enabled),
                    pause_on_quns_busy: None,
                    pause_on_session_lock: None,
                    battery_policy: None,
                })
            }
            Message::TogglePauseOnQunsBusy(enabled) => {
                self.send_command_task(Request::SetWatcherPolicy {
                    pause_on_fullscreen: None,
                    pause_on_quns_busy: Some(enabled),
                    pause_on_session_lock: None,
                    battery_policy: None,
                })
            }
            Message::TogglePauseOnSessionLock(enabled) => {
                self.send_command_task(Request::SetWatcherPolicy {
                    pause_on_fullscreen: None,
                    pause_on_quns_busy: None,
                    pause_on_session_lock: Some(enabled),
                    battery_policy: None,
                })
            }
            Message::SetBatteryPolicy(policy) => {
                self.send_command_task(Request::SetWatcherPolicy {
                    pause_on_fullscreen: None,
                    pause_on_quns_busy: None,
                    pause_on_session_lock: None,
                    battery_policy: Some(policy),
                })
            }
            Message::HudQueryChanged(q) => {
                self.hud_query = q;
                self.hud_selected = 0;
                Task::none()
            }
            Message::HudSelectIndex(idx) => {
                self.hud_selected = idx;
                self.update(Message::HudApplySelected)
            }
            Message::HudApplySelected => {
                let items = self.hud_items();
                let picked = items.get(self.hud_selected).copied().cloned();
                let Some(item) = picked else {
                    return self.close_hud_task();
                };
                let target = if self.hud_target_all {
                    TargetMonitor::All
                } else if let Some(mon) = &self.hud_cursor_monitor {
                    TargetMonitor::Id(mon.clone())
                } else {
                    TargetMonitor::All
                };
                self.last_message = format!("Quick Switcher applied '{}'", item.title);
                Task::batch([self.apply_item_task(&item, target), self.close_hud_task()])
            }
            Message::HudToggleTargetScope => {
                self.hud_target_all = !self.hud_target_all;
                Task::none()
            }
            Message::HudKeyPressed(key) => {
                if self.hud_window_id().is_none() {
                    return Task::none();
                }
                let count = self.hud_items().len();
                match key {
                    keyboard::Key::Named(Named::Escape) => self.close_hud_task(),
                    keyboard::Key::Named(Named::ArrowDown) => {
                        if count > 0 {
                            self.hud_selected = (self.hud_selected + 1) % count;
                        }
                        Task::none()
                    }
                    keyboard::Key::Named(Named::ArrowUp) => {
                        if count > 0 {
                            self.hud_selected = (self.hud_selected + count - 1) % count;
                        }
                        Task::none()
                    }
                    keyboard::Key::Named(Named::Enter) => self.update(Message::HudApplySelected),
                    keyboard::Key::Named(Named::Tab) => {
                        self.hud_target_all = !self.hud_target_all;
                        Task::none()
                    }
                    _ => Task::none(),
                }
            }
            Message::OpenMainWindow => self.open_main_window_task(),
            Message::ToggleHud => {
                if self.hud_window_id().is_some() {
                    self.close_hud_task()
                } else {
                    self.open_hud_task()
                }
            }
            Message::QuitAll => iced::exit(),
        }
    }

    fn view(&self, window_id: window::Id) -> Element<'_, Message> {
        match self.windows.get(&window_id) {
            Some(WindowKind::QuickSwitcherHud) => self.view_hud(),
            _ => self.view_main(),
        }
    }

    fn view_main(&self) -> Element<'_, Message> {
        let sidebar = self.view_sidebar();
        let top_bar = self.view_top_status_bar();

        let body: Element<'_, Message> = match self.active_tab {
            NavTab::Library => self.view_library_page(false),
            NavTab::Favorites => self.view_library_page(true),
            NavTab::Monitors => self.view_monitors_page(),
            NavTab::Settings => self.view_settings_page(),
        };

        let content = column![top_bar, horizontal_rule(1), body]
            .spacing(12)
            .padding(Padding::from([16, 20]))
            .width(Length::Fill)
            .height(Length::Fill);

        container(row![sidebar, content].height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| iced::widget::container::Style {
                background: Some(iced::Background::Color(theme::BG_BASE)),
                ..Default::default()
            })
            .into()
    }

    fn view_sidebar(&self) -> Element<'_, Message> {
        let brand = column![
            text("VESPER ENGINE")
                .size(18)
                .color(theme::ACCENT_EMERALD),
            text("Native Rust Live Wallpaper")
                .size(11)
                .color(theme::TEXT_MUTED),
        ]
        .spacing(2);

        let nav_item = |label: &'static str, tab: NavTab| {
            button(text(label).size(14))
                .width(Length::Fill)
                .padding(Padding::from([10, 12]))
                .style(theme::nav_button_style(self.active_tab == tab))
                .on_press(Message::SelectTab(tab))
        };

        let fav_count = self.library.items.iter().filter(|i| i.favorite).count();
        let fav_label = format!("Favorites ({fav_count})");

        let nav = column![
            nav_item("Library", NavTab::Library),
            button(text(fav_label).size(14))
                .width(Length::Fill)
                .padding(Padding::from([10, 12]))
                .style(theme::nav_button_style(
                    self.active_tab == NavTab::Favorites
                ))
                .on_press(Message::SelectTab(NavTab::Favorites)),
            nav_item("Monitors", NavTab::Monitors),
            nav_item("Settings", NavTab::Settings),
        ]
        .spacing(6);

        let hotkey_hint = self
            .shell_handles
            .as_ref()
            .map(|h| h.hotkey_label.as_str())
            .unwrap_or("Ctrl+Alt+Space");

        let quick_actions = column![
            button(text("Quick Switcher HUD").size(13))
                .width(Length::Fill)
                .padding(Padding::from([9, 12]))
                .style(theme::subtle_button_style)
                .on_press(Message::ToggleHud),
            text(format!("Hotkey: {hotkey_hint}"))
                .size(11)
                .color(theme::TEXT_MUTED),
        ]
        .spacing(6);

        let footer = column![
            text(&self.last_message)
                .size(11)
                .color(theme::TEXT_MUTED),
            button(text("Quit Vesper UI").size(12))
                .width(Length::Fill)
                .padding(Padding::from([7, 10]))
                .style(theme::subtle_button_style)
                .on_press(Message::QuitAll),
        ]
        .spacing(8);

        container(
            column![
                brand,
                Space::with_height(18),
                nav,
                Space::with_height(Length::Fill),
                quick_actions,
                horizontal_rule(1),
                footer,
            ]
            .spacing(12)
            .padding(16),
        )
        .width(Length::Fixed(220.0))
        .height(Length::Fill)
        .style(theme::sidebar_style)
        .into()
    }

    fn view_top_status_bar(&self) -> Element<'_, Message> {
        let (badge_text, badge_color) = if !self.daemon_online {
            ("DAEMON OFFLINE".to_string(), theme::ACCENT_DANGER)
        } else if let Some(s) = &self.status {
            if s.paused {
                let reasons: Vec<String> =
                    s.pause_reasons.iter().map(ToString::to_string).collect();
                (format!("PAUSED · {}", reasons.join(", ")), theme::ACCENT_AMBER)
            } else {
                (
                    format!("LIVE · {:.0} FPS · {}", s.measured_fps, s.gpu_backend),
                    theme::ACCENT_EMERALD,
                )
            }
        } else {
            ("CONNECTING...".to_string(), theme::ACCENT_VIOLET)
        };

        let status_pill = container(text(badge_text).size(12).color(badge_color))
            .padding(Padding::from([5, 11]))
            .style(theme::pill_style(badge_color));

        let gpu_label = self
            .status
            .as_ref()
            .map(|s| format!("{} · {}", s.gpu_adapter, s.topology))
            .unwrap_or_else(|| "Start vesper-daemon to animate your desktop".into());

        let right_controls: Element<'_, Message> = if self.daemon_online {
            let paused = self.status.as_ref().is_some_and(|s| s.paused);
            row![
                button(text("Next").size(13))
                    .padding(Padding::from([7, 14]))
                    .style(theme::subtle_button_style)
                    .on_press(Message::NextWallpaper),
                button(text(if paused { "Resume" } else { "Pause" }).size(13))
                    .padding(Padding::from([7, 14]))
                    .style(theme::primary_button_style)
                    .on_press(Message::TogglePause),
            ]
            .spacing(8)
            .into()
        } else {
            button(text("Start Daemon").size(13))
                .padding(Padding::from([7, 14]))
                .style(theme::primary_button_style)
                .on_press(Message::StartDaemon)
                .into()
        };

        row![
            column![status_pill, text(gpu_label).size(11).color(theme::TEXT_MUTED)].spacing(4),
            Space::with_width(Length::Fill),
            right_controls,
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
    }

    fn view_library_page(&self, favorites_only: bool) -> Element<'_, Message> {
        let effective_filter = if favorites_only {
            LibraryFilter::Favorites
        } else {
            self.filter
        };

        let search_bar = text_input("Search shaders or local videos...", &self.search_query)
            .on_input(Message::SearchChanged)
            .padding(10)
            .size(14)
            .style(theme::search_input_style)
            .width(Length::FillPortion(3));

        let toolbar: Element<'_, Message> = if favorites_only {
            row![
                search_bar,
                button(text("+ Add Video").size(13))
                    .padding(Padding::from([9, 14]))
                    .style(theme::primary_button_style)
                    .on_press(Message::PickVideoFile),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .into()
        } else {
            let chip = |label: &'static str, f: LibraryFilter| {
                button(text(label).size(12))
                    .padding(Padding::from([7, 12]))
                    .style(theme::nav_button_style(self.filter == f))
                    .on_press(Message::FilterChanged(f))
            };
            column![
                row![
                    search_bar,
                    button(text("+ Add Video").size(13))
                        .padding(Padding::from([9, 14]))
                        .style(theme::primary_button_style)
                        .on_press(Message::PickVideoFile),
                    button(text("Scan Folder").size(13))
                        .padding(Padding::from([9, 14]))
                        .style(theme::subtle_button_style)
                        .on_press(Message::PickVideoFolder),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    chip("All", LibraryFilter::All),
                    chip("Shaders", LibraryFilter::Shaders),
                    chip("Videos", LibraryFilter::Videos),
                    Space::with_width(Length::Fill),
                    self.view_target_monitor_chips(),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(10)
            .into()
        };

        let items = self
            .library
            .filtered(effective_filter, &self.search_query, false);

        let grid: Element<'_, Message> = if items.is_empty() {
            container(
                column![
                    text(if favorites_only {
                        "No favorite wallpapers yet"
                    } else {
                        "No wallpapers match your filter"
                    })
                    .size(16)
                    .color(theme::TEXT_PRIMARY),
                    text("Star any shader or add local MP4/WebM/MKV videos to build your collection.")
                        .size(13)
                        .color(theme::TEXT_MUTED),
                ]
                .spacing(6)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .padding(40)
            .center_x(Length::Fill)
            .into()
        } else {
            let mut rows_col = Column::new().spacing(12);
            for chunk in items.chunks(2) {
                let mut r = Row::new().spacing(12).width(Length::Fill);
                for item in chunk {
                    r = r.push(self.view_wallpaper_card(item));
                }
                if chunk.len() == 1 {
                    r = r.push(Space::with_width(Length::Fill));
                }
                rows_col = rows_col.push(r);
            }
            scrollable(rows_col.padding(Padding {
                top: 4.0,
                right: 4.0,
                bottom: 16.0,
                left: 0.0,
            }))
                .height(Length::Fill)
                .into()
        };

        column![toolbar, grid]
            .spacing(14)
            .height(Length::Fill)
            .into()
    }

    fn view_target_monitor_chips(&self) -> Element<'_, Message> {
        let mut r = row![text("Target:").size(12).color(theme::TEXT_MUTED)]
            .spacing(6)
            .align_y(Alignment::Center);

        r = r.push(
            button(text("All").size(12))
                .padding(Padding::from([5, 10]))
                .style(theme::nav_button_style(
                    self.selected_target == TargetMonitor::All,
                ))
                .on_press(Message::SelectTargetMonitor(TargetMonitor::All)),
        );

        if let Some(status) = &self.status {
            for (idx, m) in status.monitors.iter().enumerate() {
                let target = TargetMonitor::Id(m.id.clone());
                let active = self.selected_target == target;
                let label = if m.is_primary {
                    format!("Display {}*", idx + 1)
                } else {
                    format!("Display {}", idx + 1)
                };
                r = r.push(
                    button(text(label).size(12))
                        .padding(Padding::from([5, 10]))
                        .style(theme::nav_button_style(active))
                        .on_press(Message::SelectTargetMonitor(target)),
                );
            }
        }
        r.into()
    }

    fn view_wallpaper_card<'a>(&self, item: &'a LibraryItem) -> Element<'a, Message> {
        let is_active = self.status.as_ref().is_some_and(|s| {
            s.assignments
                .iter()
                .any(|a| a.source == item.source)
        });

        let swatch = container(Space::new(42, 42)).style(theme::swatch_style(item.accent_rgb));

        let badge_color = if item.is_video() {
            theme::ACCENT_VIOLET
        } else {
            theme::ACCENT_EMERALD
        };
        let badge = container(text(item.kind_badge()).size(10).color(badge_color))
            .padding(Padding::from([2, 7]))
            .style(theme::pill_style(badge_color));

        let fav_btn = button(
            text(if item.favorite { "★" } else { "☆" })
                .size(16)
                .color(if item.favorite {
                    theme::ACCENT_AMBER
                } else {
                    theme::TEXT_MUTED
                }),
        )
        .padding(Padding::from([4, 8]))
        .style(theme::subtle_button_style)
        .on_press(Message::ToggleFavorite(item.id.clone()));

        let header = row![
            swatch,
            column![
                row![text(&item.title).size(15).color(theme::TEXT_PRIMARY), badge]
                    .spacing(8)
                    .align_y(Alignment::Center),
                text(&item.subtitle).size(11).color(theme::TEXT_MUTED),
            ]
            .spacing(4)
            .width(Length::Fill),
            fav_btn,
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        let mut footer = row![].spacing(8).align_y(Alignment::Center);
        if is_active {
            footer = footer.push(
                container(text("ACTIVE").size(10).color(theme::ACCENT_EMERALD))
                    .padding(Padding::from([3, 8]))
                    .style(theme::pill_style(theme::ACCENT_EMERALD)),
            );
        }
        footer = footer.push(Space::with_width(Length::Fill));

        if !item.builtin {
            footer = footer.push(
                button(text("Remove").size(12).color(theme::ACCENT_DANGER))
                    .padding(Padding::from([6, 10]))
                    .style(theme::subtle_button_style)
                    .on_press(Message::RemoveItem(item.id.clone())),
            );
        }

        footer = footer.push(
            button(text("Apply").size(12))
                .padding(Padding::from([6, 16]))
                .style(theme::primary_button_style)
                .on_press(Message::ApplyItem(item.id.clone())),
        );

        container(column![header, footer].spacing(12))
            .width(Length::Fill)
            .padding(14)
            .style(theme::card_style(is_active))
            .into()
    }

    fn view_monitors_page(&self) -> Element<'_, Message> {
        let Some(status) = &self.status else {
            return container(
                text("Connect to vesper-daemon to inspect active displays.")
                    .size(14)
                    .color(theme::TEXT_MUTED),
            )
            .padding(24)
            .into();
        };

        let mut list = Column::new().spacing(12);
        list = list.push(
            text(format!(
                "Detected Displays ({}) · Topology: {} · Host Mode: {}",
                status.monitors.len(),
                status.topology,
                status.host_mode
            ))
            .size(14)
            .color(theme::TEXT_MUTED),
        );

        for m in &status.monitors {
            let assigned = status
                .assignments
                .iter()
                .find(|a| a.monitor_id == m.id)
                .map(|a| format!("{}  [{}]", a.source.label(), a.backend))
                .unwrap_or_else(|| "<unassigned>".into());

            let target = TargetMonitor::Id(m.id.clone());
            let selected = self.selected_target == target;

            let card = container(
                row![
                    column![
                        row![
                            text(m.id.as_str()).size(16).color(theme::TEXT_PRIMARY),
                            container(
                                text(if m.is_primary { "PRIMARY" } else { "SECONDARY" })
                                    .size(10)
                                    .color(if m.is_primary {
                                        theme::ACCENT_EMERALD
                                    } else {
                                        theme::ACCENT_VIOLET
                                    })
                            )
                            .padding(Padding::from([2, 8]))
                            .style(theme::pill_style(if m.is_primary {
                                theme::ACCENT_EMERALD
                            } else {
                                theme::ACCENT_VIOLET
                            })),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        text(format!(
                            "{}×{} @({}, {}) · DPI {}×{} ({}%)",
                            m.bounds.width,
                            m.bounds.height,
                            m.bounds.x,
                            m.bounds.y,
                            m.dpi_x,
                            m.dpi_y,
                            m.scale_percent
                        ))
                        .size(12)
                        .color(theme::TEXT_MUTED),
                        text(format!("Active: {assigned}"))
                            .size(12)
                            .color(theme::ACCENT_EMERALD),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                    button(text(if selected { "Targeted" } else { "Target This Monitor" }).size(12))
                        .padding(Padding::from([8, 14]))
                        .style(if selected {
                            theme::primary_button_style
                        } else {
                            theme::subtle_button_style
                        })
                        .on_press(Message::SelectTargetMonitor(target)),
                ]
                .align_y(Alignment::Center),
            )
            .padding(16)
            .width(Length::Fill)
            .style(theme::card_style(selected));

            list = list.push(card);
        }

        scrollable(list).height(Length::Fill).into()
    }

    fn view_settings_page(&self) -> Element<'_, Message> {
        let policy = self
            .status
            .as_ref()
            .map(|s| s.watcher.policy.clone())
            .unwrap_or_default();
        let muted = self.status.as_ref().map(|s| s.muted).unwrap_or(true);

        let perf_card = container(
            column![
                text("Performance & Playback").size(16).color(theme::TEXT_PRIMARY),
                row![
                    text(format!("Target FPS: {} FPS", self.fps_slider))
                        .size(13)
                        .width(Length::Fixed(160.0)),
                    slider(15..=120, self.fps_slider, Message::FpsChanged),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                row![
                    text(format!("Video Volume: {}%", self.volume_slider))
                        .size(13)
                        .width(Length::Fixed(160.0)),
                    slider(0..=100, self.volume_slider, Message::VolumeChanged),
                    button(text(if muted { "Unmute" } else { "Mute" }).size(12))
                        .padding(Padding::from([6, 12]))
                        .style(theme::subtle_button_style)
                        .on_press(Message::ToggleMute),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                row![
                    text("Video Fit Mode:")
                        .size(13)
                        .width(Length::Fixed(160.0)),
                    button(text("Cover").size(12))
                        .padding(Padding::from([6, 12]))
                        .style(theme::nav_button_style(self.video_fit == VideoFit::Cover))
                        .on_press(Message::SetVideoFit(VideoFit::Cover)),
                    button(text("Contain").size(12))
                        .padding(Padding::from([6, 12]))
                        .style(theme::nav_button_style(self.video_fit == VideoFit::Contain))
                        .on_press(Message::SetVideoFit(VideoFit::Contain)),
                    button(text("Stretch").size(12))
                        .padding(Padding::from([6, 12]))
                        .style(theme::nav_button_style(self.video_fit == VideoFit::Stretch))
                        .on_press(Message::SetVideoFit(VideoFit::Stretch)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(12),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::card_style(false));

        let watcher_card = container(
            column![
                text("Win32 Resource Watcher (Zero-Impact Gaming & Battery)")
                    .size(16)
                    .color(theme::TEXT_PRIMARY),
                checkbox(
                    "Automatically pause when a fullscreen game or borderless app is active",
                    policy.pause_on_fullscreen,
                )
                .on_toggle(Message::TogglePauseOnFullscreen)
                .size(16)
                .text_size(13),
                checkbox(
                    "Also treat Windows QUNS_BUSY (presentation mode) as fullscreen",
                    policy.pause_on_quns_busy,
                )
                .on_toggle(Message::TogglePauseOnQunsBusy)
                .size(16)
                .text_size(13),
                checkbox(
                    "Suspend rendering & decoding immediately on Windows session lock (Win+L)",
                    policy.pause_on_session_lock,
                )
                .on_toggle(Message::TogglePauseOnSessionLock)
                .size(16)
                .text_size(13),
                row![
                    text("Battery Policy:")
                        .size(13)
                        .width(Length::Fixed(130.0)),
                    button(text("Pause").size(12))
                        .padding(Padding::from([6, 12]))
                        .style(theme::nav_button_style(
                            policy.battery_policy == BatteryPolicy::Pause
                        ))
                        .on_press(Message::SetBatteryPolicy(BatteryPolicy::Pause)),
                    button(text("Throttle 30 FPS").size(12))
                        .padding(Padding::from([6, 12]))
                        .style(theme::nav_button_style(
                            policy.battery_policy == BatteryPolicy::ThrottleFps(30)
                        ))
                        .on_press(Message::SetBatteryPolicy(BatteryPolicy::ThrottleFps(30))),
                    button(text("Throttle 24 FPS").size(12))
                        .padding(Padding::from([6, 12]))
                        .style(theme::nav_button_style(
                            policy.battery_policy == BatteryPolicy::ThrottleFps(24)
                        ))
                        .on_press(Message::SetBatteryPolicy(BatteryPolicy::ThrottleFps(24))),
                    button(text("Ignore").size(12))
                        .padding(Padding::from([6, 12]))
                        .style(theme::nav_button_style(
                            policy.battery_policy == BatteryPolicy::Ignore
                        ))
                        .on_press(Message::SetBatteryPolicy(BatteryPolicy::Ignore)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::card_style(false));

        let daemon_card = container(
            column![
                text("Daemon & System Tray").size(16).color(theme::TEXT_PRIMARY),
                text(format!(
                    "IPC Pipe: \\\\.\\pipe\\{} · Closing this window keeps Vesper running in the system tray.",
                    self.pipe_name
                ))
                .size(12)
                .color(theme::TEXT_MUTED),
                row![
                    button(text("Start Daemon").size(13))
                        .padding(Padding::from([8, 14]))
                        .style(theme::primary_button_style)
                        .on_press(Message::StartDaemon),
                    button(text("Stop Daemon").size(13).color(theme::ACCENT_DANGER))
                        .padding(Padding::from([8, 14]))
                        .style(theme::subtle_button_style)
                        .on_press(Message::StopDaemon),
                ]
                .spacing(10),
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::card_style(false));

        scrollable(column![perf_card, watcher_card, daemon_card].spacing(14))
            .height(Length::Fill)
            .into()
    }

    fn view_hud(&self) -> Element<'_, Message> {
        let target_label = if self.hud_target_all {
            "Target: All Monitors (Tab)".to_string()
        } else if let Some(mon) = &self.hud_cursor_monitor {
            format!("Target: {} (Tab)", mon)
        } else {
            "Target: All Monitors (Tab)".to_string()
        };

        let header = row![
            text("VESPER QUICK SWITCHER")
                .size(13)
                .color(theme::ACCENT_EMERALD),
            Space::with_width(Length::Fill),
            button(text(target_label).size(11))
                .padding(Padding::from([4, 9]))
                .style(theme::subtle_button_style)
                .on_press(Message::HudToggleTargetScope),
        ]
        .align_y(Alignment::Center);

        let search = text_input("Type to filter wallpapers... (Enter to apply, Esc to close)", &self.hud_query)
            .id(hud_input_id())
            .on_input(Message::HudQueryChanged)
            .on_submit(Message::HudApplySelected)
            .padding(12)
            .size(15)
            .style(theme::search_input_style);

        let items = self.hud_items();
        let mut list = Column::new().spacing(6);
        for (idx, item) in items.iter().enumerate() {
            let selected = idx == self.hud_selected;
            let row_content = row![
                container(Space::new(26, 26)).style(theme::swatch_style(item.accent_rgb)),
                column![
                    row![
                        text(&item.title).size(14).color(theme::TEXT_PRIMARY),
                        text(if item.favorite { "★" } else { "" })
                            .size(12)
                            .color(theme::ACCENT_AMBER),
                    ]
                    .spacing(6),
                    text(item.kind_badge()).size(10).color(theme::TEXT_MUTED),
                ]
                .spacing(2)
                .width(Length::Fill),
                text(if selected { "↵ Apply" } else { "" })
                    .size(11)
                    .color(theme::ACCENT_EMERALD),
            ]
            .spacing(10)
            .align_y(Alignment::Center);

            list = list.push(
                button(row_content)
                    .width(Length::Fill)
                    .padding(Padding::from([8, 12]))
                    .style(theme::hud_row_button_style(selected))
                    .on_press(Message::HudSelectIndex(idx)),
            );
        }

        let footer = row![
            text("↑↓ Navigate · ↵ Apply · Tab Scope · Esc Close")
                .size(11)
                .color(theme::TEXT_MUTED),
            Space::with_width(Length::Fill),
            button(text("Open Library").size(11))
                .padding(Padding::from([4, 10]))
                .style(theme::subtle_button_style)
                .on_press(Message::OpenMainWindow),
        ]
        .align_y(Alignment::Center);

        container(
            column![
                header,
                search,
                scrollable(list).height(Length::Fill),
                horizontal_rule(1),
                footer,
            ]
            .spacing(10)
            .padding(16),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::hud_shell_style)
        .into()
    }
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,iced_winit=warn,iced_tiny_skia=warn")),
        )
        .init();

    let args = UiArgs::parse();

    // Create Windows system tray icon & global hotkey on the main thread before entering
    // iced/winit's Win32 message loop so WM_HOTKEY and tray notifications are dispatched.
    let tray_guard = if args.no_tray {
        None
    } else {
        Some(TrayAndHotkeyGuard::init())
    };
    let shell_handles = tray_guard.as_ref().map(|g| g.handles.clone());

    daemon(VesperApp::title, VesperApp::update, VesperApp::view)
        .subscription(VesperApp::subscription)
        .theme(VesperApp::theme)
        .style(VesperApp::style)
        .run_with(move || VesperApp::new(args, shell_handles))?;

    drop(tray_guard);
    Ok(())
}
