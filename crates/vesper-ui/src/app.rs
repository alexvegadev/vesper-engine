use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::Duration;

use iced::keyboard::key::Named;
use iced::widget::{
    Space, button, canvas, column, container, horizontal_rule, row, text, text_input,
};
use iced::{
    Alignment, Color, Element, Event, Length, Padding, Size, Subscription, Task, Theme, daemon,
    event, keyboard, time, window,
};
use tracing::info;
use vesper_protocol::{
    BatteryPolicy, DaemonStatus, MonitorId, PauseReason, Request, Response, TargetMonitor,
    VideoFit, WallpaperSource,
};

use crate::UiArgs;
use crate::ipc_client::{send_request, spawn_daemon_process};
use crate::library::{LibraryFilter, LibraryItem, LocalLibrary, VIDEO_EXTENSIONS};
use crate::monitor_cursor::active_cursor_monitor;
use crate::screens;
use crate::style::{self, AppThemeChoice};
use crate::tray::{ShellAction, ShellEventBridge};

const HUD_WIDTH: f32 = 640.0;
const HUD_HEIGHT: f32 = 440.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    Main,
    QuickSwitcherHud,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Library,
    Favorites,
    Monitors,
    Settings,
}

#[derive(Debug, Clone)]
pub enum Message {
    Noop,
    WindowOpened(window::Id, WindowKind),
    WindowCloseRequested(window::Id),
    HudUnfocused(window::Id),
    ShellAction(ShellAction),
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
    FpsSliding(u32),
    FpsCommit,
    VolumeSliding(u8),
    VolumeCommit,
    ToggleMute,
    SetVideoFit(VideoFit),
    TogglePauseOnFullscreen(bool),
    TogglePauseOnQunsBusy(bool),
    TogglePauseOnSessionLock(bool),
    SetBatteryPolicy(BatteryPolicy),
    ThemeChanged(AppThemeChoice),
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

pub fn hud_input_id() -> text_input::Id {
    text_input::Id::new("vesper-hud-search")
}

pub struct VesperApp {
    pipe_name: String,
    shell_bridge: Option<ShellEventBridge>,
    windows: BTreeMap<window::Id, WindowKind>,
    library: LocalLibrary,
    card_preview_caches: HashMap<String, canvas::Cache>,
    hud_preview_caches: HashMap<String, canvas::Cache>,
    status: Option<DaemonStatus>,
    last_message: String,
    daemon_online: bool,

    // UI state
    theme_choice: AppThemeChoice,
    active_tab: NavTab,
    search_query: String,
    filter: LibraryFilter,
    selected_target: TargetMonitor,
    video_fit: VideoFit,
    fps_slider: u32,
    fps_dragging: bool,
    volume_slider: u8,
    volume_dragging: bool,

    // Quick Switcher HUD state
    hud_query: String,
    hud_selected: usize,
    hud_cursor_monitor: Option<MonitorId>,
    hud_target_all: bool,
}

impl VesperApp {
    pub fn new(args: UiArgs, shell_bridge: Option<ShellEventBridge>) -> (Self, Task<Message>) {
        let library = LocalLibrary::load();
        let mut app = Self {
            pipe_name: args.pipe,
            shell_bridge,
            windows: BTreeMap::new(),
            library,
            card_preview_caches: HashMap::new(),
            hud_preview_caches: HashMap::new(),
            status: None,
            last_message: "Connecting to vesper-daemon...".into(),
            daemon_online: false,
            theme_choice: AppThemeChoice::VesperMidnight,
            active_tab: NavTab::Library,
            search_query: String::new(),
            filter: LibraryFilter::All,
            selected_target: TargetMonitor::All,
            video_fit: VideoFit::Cover,
            fps_slider: 60,
            fps_dragging: false,
            volume_slider: 50,
            volume_dragging: false,
            hud_query: String::new(),
            hud_selected: 0,
            hud_cursor_monitor: None,
            hud_target_all: false,
        };
        app.sync_preview_caches();

        let mut tasks = vec![app.fetch_status_task()];
        if args.hud {
            tasks.push(app.open_hud_task());
        } else if !args.tray {
            tasks.push(app.open_main_window_task());
        }

        (app, Task::batch(tasks))
    }

    pub fn title(&self, window_id: window::Id) -> String {
        match self.windows.get(&window_id) {
            Some(WindowKind::QuickSwitcherHud) => "Vesper Quick Switcher".into(),
            _ => "Vesper Engine".into(),
        }
    }

    pub fn theme(&self, _window_id: window::Id) -> Theme {
        self.theme_choice.to_theme()
    }

    pub fn style(&self, theme: &Theme) -> daemon::Appearance {
        daemon::Appearance {
            background_color: Color::TRANSPARENT,
            text_color: theme.palette().text,
        }
    }

    /// Declarative, event-driven subscriptions:
    /// - Zero 60ms timers (tray & hotkey use a native blocking channel bridge)
    /// - Zero status polling when minimized to tray
    /// - Keyboard & focus listeners active ONLY when the Quick Switcher HUD is open
    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![window::close_requests().map(Message::WindowCloseRequested)];

        if let Some(bridge) = &self.shell_bridge {
            subs.push(bridge.subscription().map(Message::ShellAction));
        }

        // Only poll daemon telemetry while a window is visibly open (every 3s).
        if !self.windows.is_empty() {
            subs.push(time::every(Duration::from_secs(3)).map(|_| Message::RefreshStatus));
        }

        if self.hud_window_id().is_some() {
            subs.push(keyboard::on_key_press(|key, _mods| {
                Some(Message::HudKeyPressed(key))
            }));
            subs.push(event::listen_with(|ev, _status, id| {
                if matches!(ev, Event::Window(window::Event::Unfocused)) {
                    Some(Message::HudUnfocused(id))
                } else {
                    None
                }
            }));
        }

        Subscription::batch(subs)
    }

    fn sync_preview_caches(&mut self) {
        for item in &self.library.items {
            self.card_preview_caches.entry(item.id.clone()).or_default();
            self.hud_preview_caches.entry(item.id.clone()).or_default();
        }
    }

    fn clear_active_preview_caches(&mut self) {
        for cache in self.card_preview_caches.values_mut() {
            cache.clear();
        }
    }

    fn clear_hud_caches(&mut self) {
        for cache in self.hud_preview_caches.values_mut() {
            cache.clear();
        }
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
            size: Size::new(1120.0, 720.0),
            min_size: Some(Size::new(820.0, 560.0)),
            position: window::Position::Centered,
            decorations: true,
            transparent: false,
            resizable: true,
            exit_on_close_request: false,
            ..Default::default()
        });
        self.windows.insert(id, WindowKind::Main);
        Task::batch([
            open_task.map(move |wid| Message::WindowOpened(wid, WindowKind::Main)),
            self.fetch_status_task(),
        ])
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
        self.clear_hud_caches();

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

    fn save_library_task(&self) -> Task<Message> {
        let snapshot = self.library.clone();
        Task::perform(snapshot.save_async(), |_| Message::Noop)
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
        self.library
            .filtered(LibraryFilter::All, &self.hud_query, true)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Noop => Task::none(),
            Message::WindowOpened(id, kind) => {
                self.windows.insert(id, kind);
                if kind == WindowKind::QuickSwitcherHud {
                    return Task::batch([window::gain_focus(id), text_input::focus(hud_input_id())]);
                }
                Task::none()
            }
            Message::WindowCloseRequested(id) => {
                let kind = self.windows.remove(&id);
                if self.shell_bridge.is_none() && self.windows.is_empty() {
                    return iced::exit();
                }
                if kind == Some(WindowKind::Main) {
                    info!("main window hidden to system tray");
                }
                window::close(id)
            }
            Message::HudUnfocused(id) => {
                if self.windows.get(&id) == Some(&WindowKind::QuickSwitcherHud) {
                    return self.close_hud_task();
                }
                Task::none()
            }
            Message::ShellAction(action) => match action {
                ShellAction::OpenMainWindow => self.open_main_window_task(),
                ShellAction::ToggleQuickSwitcher => {
                    if self.hud_window_id().is_some() {
                        self.close_hud_task()
                    } else {
                        self.open_hud_task()
                    }
                }
                ShellAction::NextWallpaper => self.send_command_task(Request::Next {
                    target: TargetMonitor::All,
                }),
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
                    self.send_command_task(req)
                }
                ShellAction::StopDaemon => self.send_command_task(Request::Shutdown),
                ShellAction::QuitUi => iced::exit(),
            },
            Message::RefreshStatus => self.fetch_status_task(),
            Message::StatusReceived(result) => {
                match result {
                    Ok(Response::Status(status)) => {
                        let assignments_changed = self
                            .status
                            .as_ref()
                            .is_none_or(|prev| prev.assignments != status.assignments);
                        self.daemon_online = true;
                        if !self.fps_dragging {
                            self.fps_slider = status.target_fps;
                        }
                        if !self.volume_dragging {
                            self.volume_slider = (status.volume * 100.0).round() as u8;
                        }
                        self.status = Some(status);
                        if assignments_changed {
                            self.clear_active_preview_caches();
                        }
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
                    self.last_message = if fav {
                        "Added to favorites".into()
                    } else {
                        "Removed from favorites".into()
                    };
                    return self.save_library_task();
                }
                Task::none()
            }
            Message::RemoveItem(id) => {
                if self.library.remove_item(&id) {
                    self.card_preview_caches.remove(&id);
                    self.hud_preview_caches.remove(&id);
                    self.last_message = "Removed wallpaper from library".into();
                    return self.save_library_task();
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
                    self.sync_preview_caches();
                    self.last_message = format!("Added {added} video(s) to library");
                    return self.save_library_task();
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
                        self.sync_preview_caches();
                        self.last_message =
                            format!("Imported {count} video(s) from {}", dir.display());
                        return self.save_library_task();
                    } else {
                        self.last_message = format!("No new videos found in {}", dir.display());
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
            Message::FpsSliding(fps) => {
                self.fps_slider = fps;
                self.fps_dragging = true;
                Task::none()
            }
            Message::FpsCommit => {
                self.fps_dragging = false;
                self.send_command_task(Request::SetFps {
                    fps: self.fps_slider,
                })
            }
            Message::VolumeSliding(pct) => {
                self.volume_slider = pct;
                self.volume_dragging = true;
                Task::none()
            }
            Message::VolumeCommit => {
                self.volume_dragging = false;
                self.send_command_task(Request::SetVolume {
                    volume: self.volume_slider as f32 / 100.0,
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
                self.last_message = format!("Default video scaling set to {fit}");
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
            Message::ThemeChanged(choice) => {
                self.theme_choice = choice;
                self.last_message = format!("Theme switched to {choice}");
                Task::none()
            }
            Message::HudQueryChanged(q) => {
                self.hud_query = q;
                self.hud_selected = 0;
                self.clear_hud_caches();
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
                            self.clear_hud_caches();
                        }
                        Task::none()
                    }
                    keyboard::Key::Named(Named::ArrowUp) => {
                        if count > 0 {
                            self.hud_selected = (self.hud_selected + count - 1) % count;
                            self.clear_hud_caches();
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

    pub fn view(&self, window_id: window::Id) -> Element<'_, Message> {
        match self.windows.get(&window_id) {
            Some(WindowKind::QuickSwitcherHud) => {
                let items = self.hud_items();
                screens::hud::view(
                    &items,
                    &self.hud_preview_caches,
                    &self.hud_query,
                    self.hud_selected,
                    self.hud_cursor_monitor.as_ref(),
                    self.hud_target_all,
                )
            }
            _ => self.view_main(),
        }
    }

    fn view_main(&self) -> Element<'_, Message> {
        let hotkey_label = self
            .shell_bridge
            .as_ref()
            .map(|b| b.hotkey_label.as_str())
            .unwrap_or("Ctrl+Alt+Space");

        let sidebar = self.view_sidebar(hotkey_label);
        let top_bar = self.view_top_bar();

        let screen: Element<'_, Message> = match self.active_tab {
            NavTab::Library => screens::library::view(
                &self.library,
                self.status.as_ref(),
                &self.card_preview_caches,
                false,
                self.filter,
                &self.search_query,
                &self.selected_target,
            ),
            NavTab::Favorites => screens::library::view(
                &self.library,
                self.status.as_ref(),
                &self.card_preview_caches,
                true,
                LibraryFilter::Favorites,
                &self.search_query,
                &self.selected_target,
            ),
            NavTab::Monitors => screens::monitors::view(self.status.as_ref(), &self.selected_target),
            NavTab::Settings => screens::settings::view(
                self.status.as_ref(),
                &self.pipe_name,
                hotkey_label,
                self.theme_choice,
                self.video_fit,
                self.fps_slider,
                self.volume_slider,
            ),
        };

        let content = column![top_bar, screen]
            .spacing(16)
            .padding(Padding::from([16, 22]))
            .width(Length::Fill)
            .height(Length::Fill);

        container(row![sidebar, content].height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(style::app_canvas_bg)
            .into()
    }

    fn view_sidebar(&self, hotkey_label: &str) -> Element<'_, Message> {
        let fav_count = self.library.items.iter().filter(|i| i.favorite).count();
        let total_count = self.library.items.len();

        let brand = column![
            text("VESPER ENGINE").size(18).style(style::primary_text),
            text("Live Wallpaper Engine · Win11")
                .size(11)
                .style(style::muted_text),
        ]
        .spacing(2);

        let nav_btn = |label: String, tab: NavTab| {
            button(text(label).size(14))
                .width(Length::Fill)
                .padding(Padding::from([10, 13]))
                .style(style::nav_button(self.active_tab == tab))
                .on_press(Message::SelectTab(tab))
        };

        let mon_count = self.status.as_ref().map(|s| s.monitors.len()).unwrap_or(0);

        let nav = column![
            nav_btn(format!("Library ({total_count})"), NavTab::Library),
            nav_btn(format!("Favorites ({fav_count})"), NavTab::Favorites),
            nav_btn(format!("Monitors ({mon_count})"), NavTab::Monitors),
            nav_btn("Settings".into(), NavTab::Settings),
        ]
        .spacing(6);

        let quick_switcher_box = container(
            column![
                button(text("Quick Switcher HUD").size(13))
                    .width(Length::Fill)
                    .padding(Padding::from([9, 12]))
                    .style(style::subtle_button)
                    .on_press(Message::ToggleHud),
                text(format!("Global Hotkey: {hotkey_label}"))
                    .size(11)
                    .style(|t| iced::widget::text::Style {
                        color: Some(style::muted_text_color(t)),
                    }),
            ]
            .spacing(6),
        )
        .padding(10)
        .width(Length::Fill)
        .style(style::card(false));

        let footer = column![
            text(&self.last_message)
                .size(11)
                .style(|t| iced::widget::text::Style {
                    color: Some(style::muted_text_color(t)),
                }),
            button(text("Quit Vesper UI").size(12))
                .width(Length::Fill)
                .padding(Padding::from([8, 10]))
                .style(style::subtle_button)
                .on_press(Message::QuitAll),
        ]
        .spacing(8);

        container(
            column![
                brand,
                Space::with_height(14),
                nav,
                Space::with_height(Length::Fill),
                quick_switcher_box,
                horizontal_rule(1),
                footer,
            ]
            .spacing(12)
            .padding(16),
        )
        .width(Length::Fixed(232.0))
        .height(Length::Fill)
        .style(style::sidebar_surface)
        .into()
    }

    fn view_top_bar(&self) -> Element<'_, Message> {
        let (badge_text, badge_color) = if !self.daemon_online {
            ("● DAEMON OFFLINE".to_string(), Color::from_rgb(0.92, 0.34, 0.42))
        } else if let Some(s) = &self.status {
            if s.paused {
                let reasons: Vec<String> =
                    s.pause_reasons.iter().map(ToString::to_string).collect();
                (
                    format!("❚❚ PAUSED · {}", reasons.join(", ")),
                    Color::from_rgb(0.96, 0.72, 0.28),
                )
            } else {
                (
                    format!("● LIVE · {:.0} FPS · {}", s.measured_fps, s.gpu_backend),
                    Color::from_rgb(0.16, 0.85, 0.69),
                )
            }
        } else {
            ("◌ CONNECTING...".to_string(), Color::from_rgb(0.55, 0.44, 0.96))
        };

        let status_pill = container(text(badge_text).size(12).color(badge_color))
            .padding(Padding::from([5, 11]))
            .style(style::pill(badge_color));

        let subtitle = self
            .status
            .as_ref()
            .map(|s| format!("{} · {} · {} display(s)", s.gpu_adapter, s.topology, s.monitors.len()))
            .unwrap_or_else(|| "Click 'Start Daemon' to animate your Windows desktop".into());

        let right_controls: Element<'_, Message> = if self.daemon_online {
            let paused = self.status.as_ref().is_some_and(|s| s.paused);
            row![
                button(text("Next").size(13))
                    .padding(Padding::from([8, 15]))
                    .style(style::subtle_button)
                    .on_press(Message::NextWallpaper),
                button(text(if paused { "Resume" } else { "Pause" }).size(13))
                    .padding(Padding::from([8, 16]))
                    .style(style::primary_button)
                    .on_press(Message::TogglePause),
            ]
            .spacing(8)
            .into()
        } else {
            button(text("Start Daemon").size(13))
                .padding(Padding::from([8, 16]))
                .style(style::primary_button)
                .on_press(Message::StartDaemon)
                .into()
        };

        container(
            row![
                column![
                    status_pill,
                    text(subtitle).size(11).style(|t| iced::widget::text::Style {
                        color: Some(style::muted_text_color(t)),
                    }),
                ]
                .spacing(5),
                Space::with_width(Length::Fill),
                right_controls,
            ]
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([12, 16]))
        .width(Length::Fill)
        .style(style::top_bar_surface)
        .into()
    }
}
