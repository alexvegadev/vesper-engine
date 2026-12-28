use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::keyboard::key::Named;
use iced::mouse;
use iced::widget::{
    Space, button, column, container, image as iced_image, mouse_area, row, stack, text,
    text_input, tooltip,
};
use iced::{
    Alignment, Color, Element, Event, Length, Padding, Size, Subscription, Task, Theme, daemon,
    event, keyboard, time, window,
};
use tokio::sync::Semaphore;
use tracing::info;
use vesper_catalog::{
    CatalogClient, CatalogEntry, DEFAULT_GITHUB_REPO, InstallMode, InstalledPackage,
    UpdateApplyOutcome, UpdateCheckResult, UpdateClient, apply_verified_update,
    default_packages_dir, default_update_staging_dir, detect_install_mode,
};
use vesper_protocol::{
    BatteryPolicy, DaemonStatus, MonitorId, PauseReason, Request, Response, StartupStatus,
    TargetMonitor, UiActivationCommand, VideoFit, WallpaperSource,
};

use crate::UiArgs;
use crate::ipc_client::{PersistentIpcClient, spawn_daemon_process};
use crate::library::{LibraryFilter, LibraryItem, LocalLibrary, VIDEO_EXTENSIONS, WEB_EXTENSIONS};
use crate::monitor_cursor::active_cursor_monitor;
use crate::screens;
use crate::screens::discover::{DiscoverSource, entry_thumb_key};
use crate::single_instance;
use crate::style::{self, AppThemeChoice};
use crate::thumbs::{self, DecodedThumb};
use crate::widgets::{IconColor, IconKind, icon, preview, rounded_top};
use crate::win32_chrome::{ResizeEdge, begin_edge_resize};

const HUD_WIDTH: f32 = 640.0;
const HUD_HEIGHT: f32 = 440.0;

/// Maximum decoded Discover thumbnails retained in RAM/VRAM (~31 MB at 440×248 RGBA).
const MAX_CATALOG_THUMBS: usize = 72;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    Main,
    QuickSwitcherHud,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Library,
    Favorites,
    Discover,
    Monitors,
    Settings,
}

#[derive(Debug, Clone)]
pub enum Message {
    Noop,
    WindowOpened(window::Id, WindowKind),
    WindowCloseRequested(window::Id),
    HudUnfocused(window::Id),
    // Frameless ("headless") window chrome actions
    DragWindow,
    MinimizeWindow,
    ToggleMaximizeWindow,
    MaximizedState(bool),
    CloseMainWindow,
    ShowSystemMenu,
    ResizeWindow(ResizeEdge),
    UiActivation(UiActivationCommand),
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
    PickWebFile,
    WebFilePicked(Option<PathBuf>),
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
    ToggleAudioLoopback(bool),
    ToggleAudioAutoMute(bool),
    ToggleAutoThemeDwm(bool),
    ToggleStartup(bool),
    StartupUpdated(Result<StartupStatus, String>),
    ThemeChanged(AppThemeChoice),
    // Phase 5+: Online Catalog (Aura sources), Async Thumbnails & Self-Updater
    CatalogSourceSelected(DiscoverSource),
    CatalogQueryChanged(String),
    CatalogNextPage,
    CatalogPrevPage,
    CatalogFetch,
    CatalogFetched(Result<Vec<CatalogEntry>, String>),
    CatalogThumbLoaded(String, Option<DecodedThumb>),
    LocalThumbLoaded(String, Option<DecodedThumb>),
    CatalogDownloadAndApply(CatalogEntry),
    CatalogDownloaded(Result<(InstalledPackage, [u8; 3]), String>),
    CheckForUpdates,
    StartupUpdateCheckFinished(Result<UpdateCheckResult, String>),
    UpdateCheckFinished(Result<UpdateCheckResult, String>),
    InstallUpdate,
    UpdateInstallFinished(Result<UpdateApplyOutcome, String>),
    // Quick Switcher HUD messages
    HudQueryChanged(String),
    HudSelectIndex(usize),
    HudApplySelected,
    HudToggleTargetScope,
    HudKeyPressed(keyboard::Key),
    OpenMainWindow,
    ToggleHud,
}

pub fn hud_input_id() -> text_input::Id {
    text_input::Id::new("vesper-hud-search")
}

pub struct VesperApp {
    pipe_name: String,
    no_auto_daemon: bool,
    auto_start_attempted: bool,
    exit_after_command: bool,
    ipc_client: PersistentIpcClient,
    catalog_client: Option<CatalogClient>,
    app_icon_rgba: Vec<u8>,
    app_icon_handle: iced_image::Handle,
    windows: BTreeMap<window::Id, WindowKind>,
    library: LocalLibrary,
    local_thumbs: HashMap<String, iced_image::Handle>,
    local_thumbs_pending: HashSet<String>,
    catalog_thumbs: HashMap<String, iced_image::Handle>,
    catalog_thumbs_order: VecDeque<String>,
    catalog_thumbs_pending: HashSet<String>,
    thumb_semaphore: Arc<Semaphore>,
    status: Option<DaemonStatus>,
    local_startup: StartupStatus,
    last_message: String,
    daemon_online: bool,
    connecting: bool,

    // UI state
    main_maximized: bool,
    last_titlebar_press: Option<Instant>,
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

    // Online catalog & updater state
    catalog_source: DiscoverSource,
    catalog_query: String,
    catalog_page: u32,
    catalog_entries: Vec<CatalogEntry>,
    catalog_loading: bool,
    catalog_downloading_id: Option<String>,
    catalog_error: Option<String>,
    install_mode: InstallMode,
    update_status: String,
    available_update: Option<UpdateCheckResult>,
    update_checking: bool,
    update_installing: bool,
}

impl VesperApp {
    pub fn new(args: UiArgs) -> (Self, Task<Message>) {
        let library = LocalLibrary::load();
        let app_icon_rgba = vesper_host::generate_vesper_icon_rgba(64);
        let app_icon_handle = iced_image::Handle::from_rgba(64, 64, app_icon_rgba.clone());
        let ipc_client = PersistentIpcClient::new(&args.pipe);
        let catalog_client = CatalogClient::new().ok();
        let local_startup = vesper_host::query_startup_status();
        let mut app = Self {
            pipe_name: args.pipe,
            no_auto_daemon: args.no_auto_daemon,
            auto_start_attempted: false,
            exit_after_command: false,
            ipc_client,
            catalog_client,
            app_icon_rgba,
            app_icon_handle,
            windows: BTreeMap::new(),
            library,
            local_thumbs: thumbs::builtin_thumbnails(),
            local_thumbs_pending: HashSet::new(),
            catalog_thumbs: HashMap::new(),
            catalog_thumbs_order: VecDeque::new(),
            catalog_thumbs_pending: HashSet::new(),
            thumb_semaphore: Arc::new(Semaphore::new(6)),
            status: None,
            local_startup,
            last_message: String::new(),
            daemon_online: false,
            connecting: true,
            main_maximized: false,
            last_titlebar_press: None,
            theme_choice: AppThemeChoice::VesperObsidian,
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
            catalog_source: DiscoverSource::All,
            catalog_query: String::new(),
            catalog_page: 1,
            catalog_entries: Vec::new(),
            catalog_loading: false,
            catalog_downloading_id: None,
            catalog_error: None,
            install_mode: detect_install_mode(),
            update_status: "Up to date check ready".into(),
            available_update: None,
            update_checking: false,
            update_installing: false,
        };

        let startup_update_task = Task::perform(
            async move {
                let client = UpdateClient::new().map_err(|e| e.to_string())?;
                client
                    .check_latest(env!("CARGO_PKG_VERSION"), DEFAULT_GITHUB_REPO)
                    .await
                    .map_err(|e| e.to_string())
            },
            Message::StartupUpdateCheckFinished,
        );

        let mut tasks = vec![
            app.fetch_status_task(),
            app.load_missing_local_thumbs_task(),
            startup_update_task,
        ];
        if args.hud {
            tasks.push(app.open_hud_task());
        } else {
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
    /// - Single-instance activation pipe listener (wakes on daemon tray clicks, hotkey, or re-launch)
    /// - Status telemetry polling every 3 s while a UI window is open
    /// - Keyboard & focus listeners active ONLY when the Quick Switcher HUD is open
    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            window::close_requests().map(Message::WindowCloseRequested),
            single_instance::activation_subscription(self.pipe_name.clone())
                .map(Message::UiActivation),
        ];

        // Poll daemon telemetry while a window is visibly open (every 3s).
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

    fn load_missing_local_thumbs_task(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        for item in &self.library.items {
            if self.local_thumbs.contains_key(&item.id)
                || self.local_thumbs_pending.contains(&item.id)
            {
                continue;
            }
            if let Some(path) = item.thumbnail_source_path() {
                let id = item.id.clone();
                self.local_thumbs_pending.insert(id.clone());
                let sem = self.thumb_semaphore.clone();
                tasks.push(Task::perform(
                    async move {
                        let _permit = sem.acquire_owned().await.ok();
                        let decoded = thumbs::load_local_thumbnail(path).await;
                        (id, decoded)
                    },
                    |(id, decoded)| Message::LocalThumbLoaded(id, decoded),
                ));
            }
        }
        Task::batch(tasks)
    }

    fn spawn_catalog_thumb_tasks(&mut self, entries: &[CatalogEntry]) -> Task<Message> {
        let Some(client) = self
            .catalog_client
            .clone()
            .or_else(|| CatalogClient::new().ok())
        else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        for entry in entries {
            if entry.preview_url.is_empty() {
                continue;
            }
            let key = entry_thumb_key(entry);
            if self.catalog_thumbs.contains_key(&key) || self.catalog_thumbs_pending.contains(&key)
            {
                continue;
            }
            self.catalog_thumbs_pending.insert(key.clone());
            let client = client.clone();
            let url = entry.preview_url.clone();
            let sem = self.thumb_semaphore.clone();
            tasks.push(Task::perform(
                async move {
                    let _permit = sem.acquire_owned().await.ok();
                    let decoded = thumbs::fetch_remote_thumbnail(client, key.clone(), url).await;
                    (key, decoded)
                },
                |(key, decoded)| Message::CatalogThumbLoaded(key, decoded),
            ));
        }
        Task::batch(tasks)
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

    fn vesper_window_icon(&self) -> Option<window::Icon> {
        const SIZE: u32 = 64;
        window::icon::from_rgba(self.app_icon_rgba.clone(), SIZE, SIZE).ok()
    }

    fn insert_catalog_thumb(&mut self, key: String, handle: iced_image::Handle) {
        if self.catalog_thumbs.insert(key.clone(), handle).is_none() {
            self.catalog_thumbs_order.push_back(key);
            while self.catalog_thumbs.len() > MAX_CATALOG_THUMBS {
                if let Some(evicted) = self.catalog_thumbs_order.pop_front() {
                    self.catalog_thumbs.remove(&evicted);
                } else {
                    break;
                }
            }
        }
    }

    fn release_transient_caches(&mut self) {
        self.catalog_thumbs.clear();
        self.catalog_thumbs_order.clear();
        self.catalog_thumbs_pending.clear();
    }

    fn open_main_window_task(&mut self) -> Task<Message> {
        if let Some(id) = self.main_window_id() {
            return Task::batch([window::minimize(id, false), window::gain_focus(id)]);
        }

        let (id, open_task) = window::open(window::Settings {
            size: Size::new(1140.0, 730.0),
            min_size: Some(Size::new(860.0, 580.0)),
            position: window::Position::Centered,
            decorations: false,
            transparent: true,
            resizable: true,
            exit_on_close_request: false,
            icon: self.vesper_window_icon(),
            ..Default::default()
        });
        self.main_maximized = false;
        self.windows.insert(id, WindowKind::Main);
        let mut tasks = vec![
            open_task.map(move |wid| Message::WindowOpened(wid, WindowKind::Main)),
            self.fetch_status_task(),
        ];
        if self.active_tab == NavTab::Discover && !self.catalog_entries.is_empty() {
            let entries = self.catalog_entries.clone();
            tasks.push(self.spawn_catalog_thumb_tasks(&entries));
        }
        Task::batch(tasks)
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
            icon: self.vesper_window_icon(),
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
            if self.windows.is_empty() && !self.exit_after_command {
                return iced::exit();
            }
            return window::close(id);
        }
        Task::none()
    }

    fn fetch_status_task(&self) -> Task<Message> {
        let ipc = self.ipc_client.clone();
        Task::perform(
            async move { ipc.send_request(Request::Status).await },
            Message::StatusReceived,
        )
    }

    fn send_command_task(&self, request: Request) -> Task<Message> {
        let ipc = self.ipc_client.clone();
        Task::perform(
            async move { ipc.send_request(request).await },
            Message::CommandFinished,
        )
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
            WallpaperSource::Web { url, muted } => Request::ApplyWeb {
                url: url.clone(),
                target,
                muted: *muted,
            },
            WallpaperSource::Image { path, fit } => Request::ApplyImage {
                path: path.clone(),
                target,
                fit: *fit,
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
                    return Task::batch([
                        window::gain_focus(id),
                        text_input::focus(hud_input_id()),
                    ]);
                }
                Task::none()
            }
            Message::WindowCloseRequested(id) => {
                let kind = self.windows.remove(&id);
                if self.windows.is_empty() {
                    if self.exit_after_command {
                        return window::close(id);
                    }
                    info!(
                        "all UI windows closed; exiting vesper-ui (vesper-daemon remains in tray)"
                    );
                    return iced::exit();
                }
                if kind == Some(WindowKind::Main) {
                    self.release_transient_caches();
                }
                window::close(id)
            }
            Message::HudUnfocused(id) => {
                if self.windows.get(&id) == Some(&WindowKind::QuickSwitcherHud) {
                    return self.close_hud_task();
                }
                Task::none()
            }
            Message::DragWindow => {
                let now = Instant::now();
                let is_double_click = self
                    .last_titlebar_press
                    .is_some_and(|prev| now.duration_since(prev) <= Duration::from_millis(350));
                if is_double_click {
                    self.last_titlebar_press = None;
                    return self.update(Message::ToggleMaximizeWindow);
                }
                self.last_titlebar_press = Some(now);
                if let Some(id) = self.main_window_id() {
                    return window::drag(id);
                }
                Task::none()
            }
            Message::MinimizeWindow => {
                if let Some(id) = self.main_window_id() {
                    return window::minimize(id, true);
                }
                Task::none()
            }
            Message::ToggleMaximizeWindow => {
                if let Some(id) = self.main_window_id() {
                    return window::toggle_maximize(id)
                        .chain(window::get_maximized(id).map(Message::MaximizedState));
                }
                Task::none()
            }
            Message::MaximizedState(max) => {
                self.main_maximized = max;
                Task::none()
            }
            Message::CloseMainWindow => {
                if let Some(id) = self.main_window_id() {
                    return self.update(Message::WindowCloseRequested(id));
                }
                Task::none()
            }
            Message::ShowSystemMenu => {
                if let Some(id) = self.main_window_id() {
                    return window::show_system_menu(id);
                }
                Task::none()
            }
            Message::ResizeWindow(edge) => {
                if let Some(id) = self.main_window_id() {
                    if !self.main_maximized {
                        return window::run_with_handle(id, move |handle| {
                            begin_edge_resize(&handle, edge);
                        })
                        .discard();
                    }
                }
                Task::none()
            }
            Message::UiActivation(cmd) => match cmd {
                UiActivationCommand::OpenMain => self.open_main_window_task(),
                UiActivationCommand::ToggleHud => {
                    if self.hud_window_id().is_some() {
                        self.close_hud_task()
                    } else {
                        self.open_hud_task()
                    }
                }
                UiActivationCommand::Quit => iced::exit(),
            },
            Message::RefreshStatus => self.fetch_status_task(),
            Message::StatusReceived(result) => {
                self.connecting = false;
                match result {
                    Ok(Response::Status(status)) => {
                        let was_online = self.daemon_online;
                        self.daemon_online = true;
                        self.auto_start_attempted = true;
                        if !was_online {
                            self.last_message.clear();
                        }
                        if !self.fps_dragging {
                            self.fps_slider = status.target_fps;
                        }
                        if !self.volume_dragging {
                            self.volume_slider = (status.volume * 100.0).round() as u8;
                        }
                        self.local_startup = status.startup.clone();
                        self.status = Some(status);
                    }
                    Ok(_) => {}
                    Err(err) => {
                        self.daemon_online = false;
                        self.status = None;
                        if !self.no_auto_daemon && !self.auto_start_attempted {
                            self.auto_start_attempted = true;
                            info!("vesper-daemon offline on UI launch; starting it automatically");
                            return self.update(Message::StartDaemon);
                        }
                        self.last_message = err;
                    }
                }
                Task::none()
            }
            Message::CommandFinished(result) => {
                if self.exit_after_command {
                    return iced::exit();
                }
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
                if tab == NavTab::Discover
                    && self.catalog_entries.is_empty()
                    && !self.catalog_loading
                {
                    return self.update(Message::CatalogFetch);
                }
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
                    self.local_thumbs.remove(&id);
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
                        self.last_message =
                            format!("Imported {count} video(s) from {}", dir.display());
                        return self.save_library_task();
                    } else {
                        self.last_message = format!("No new videos found in {}", dir.display());
                    }
                }
                Task::none()
            }
            Message::PickWebFile => Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .set_title("Add Interactive HTML / WebGL Wallpaper")
                        .add_filter("HTML Wallpapers", WEB_EXTENSIONS)
                        .pick_file()
                        .await
                        .map(|h| h.path().to_path_buf())
                },
                Message::WebFilePicked,
            ),
            Message::WebFilePicked(file) => {
                if let Some(path) = file {
                    if let Some(item) = self.library.add_web_file(&path) {
                        self.last_message = format!("Added web wallpaper '{}'", item.title);
                        return self.save_library_task();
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
            Message::StartDaemon => match spawn_daemon_process(&self.pipe_name) {
                Ok(()) => {
                    self.connecting = true;
                    self.last_message.clear();
                    let ipc = self.ipc_client.clone();
                    Task::perform(
                        async move {
                            let mut last_res = Err("daemon offline".to_string());
                            for delay_ms in [350u64, 450, 600, 800, 1000] {
                                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                                last_res = ipc.send_request(Request::Status).await;
                                if last_res.is_ok() {
                                    break;
                                }
                            }
                            last_res
                        },
                        Message::StatusReceived,
                    )
                }
                Err(err) => {
                    self.last_message = err;
                    self.fetch_status_task()
                }
            },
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
            Message::ToggleAudioLoopback(enabled) => {
                self.send_command_task(Request::SetAudioPolicy {
                    loopback_enabled: Some(enabled),
                    auto_mute_on_external_audio: None,
                })
            }
            Message::ToggleAudioAutoMute(enabled) => {
                self.send_command_task(Request::SetAudioPolicy {
                    loopback_enabled: None,
                    auto_mute_on_external_audio: Some(enabled),
                })
            }
            Message::ToggleAutoThemeDwm(enabled) => {
                self.send_command_task(Request::SetAutoTheme { enabled })
            }
            Message::ToggleStartup(enabled) => {
                if self.daemon_online {
                    self.send_command_task(Request::SetStartup { enabled })
                } else {
                    Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || {
                                vesper_host::set_startup_enabled(enabled).map_err(|e| e.to_string())
                            })
                            .await
                            .map_err(|e| format!("startup worker panicked: {e}"))?
                        },
                        Message::StartupUpdated,
                    )
                }
            }
            Message::StartupUpdated(res) => {
                match res {
                    Ok(status) => {
                        self.last_message = if status.enabled {
                            "Windows logon startup enabled".into()
                        } else {
                            "Windows logon startup disabled".into()
                        };
                        self.local_startup = status;
                    }
                    Err(err) => {
                        self.last_message = format!("Startup error: {err}");
                        self.local_startup = vesper_host::query_startup_status();
                    }
                }
                Task::none()
            }
            Message::ThemeChanged(choice) => {
                self.theme_choice = choice;
                self.last_message = format!("Theme switched to {choice}");
                Task::none()
            }
            Message::CatalogSourceSelected(source) => {
                self.catalog_source = source;
                self.catalog_page = 1;
                self.catalog_entries.clear();
                self.catalog_error = None;
                self.update(Message::CatalogFetch)
            }
            Message::CatalogQueryChanged(q) => {
                self.catalog_query = q;
                self.catalog_page = 1;
                Task::none()
            }
            Message::CatalogNextPage => {
                self.catalog_page = self.catalog_page.saturating_add(1);
                self.update(Message::CatalogFetch)
            }
            Message::CatalogPrevPage => {
                if self.catalog_page > 1 {
                    self.catalog_page -= 1;
                    return self.update(Message::CatalogFetch);
                }
                Task::none()
            }
            Message::CatalogFetch => {
                self.catalog_loading = true;
                self.catalog_error = None;
                let source = self.catalog_source;
                let query = self.catalog_query.clone();
                let page = self.catalog_page;
                let client_opt = self.catalog_client.clone();
                Task::perform(
                    async move {
                        let client = match client_opt {
                            Some(c) => c,
                            None => CatalogClient::new().map_err(|e| e.to_string())?,
                        };
                        match source {
                            DiscoverSource::All => client
                                .fetch_all_aura_sources(&query, page)
                                .await
                                .map_err(|e| e.to_string()),
                            DiscoverSource::MotionBgs => client
                                .fetch_motionbgs(&query, page)
                                .await
                                .map_err(|e| e.to_string()),
                            DiscoverSource::LiveWallpapers4Free => client
                                .fetch_livewallpapers4free(&query, page, 18)
                                .await
                                .map_err(|e| e.to_string()),
                            DiscoverSource::BingDaily => {
                                client.fetch_bing_daily(8).await.map_err(|e| e.to_string())
                            }
                            DiscoverSource::Wallhaven => client
                                .search_wallhaven(&query, None, page)
                                .await
                                .map_err(|e| e.to_string()),
                            DiscoverSource::DenverCoder1 => client
                                .fetch_denvercoder1(&query, page, 24)
                                .await
                                .map_err(|e| e.to_string()),
                        }
                    },
                    Message::CatalogFetched,
                )
            }
            Message::CatalogFetched(res) => {
                self.catalog_loading = false;
                match res {
                    Ok(entries) => {
                        self.last_message = format!("Loaded {} online wallpaper(s)", entries.len());
                        let thumb_task = self.spawn_catalog_thumb_tasks(&entries);
                        self.catalog_entries = entries;
                        self.catalog_error = None;
                        thumb_task
                    }
                    Err(err) => {
                        self.catalog_error = Some(err.clone());
                        self.last_message = format!("Catalog error: {err}");
                        Task::none()
                    }
                }
            }
            Message::CatalogThumbLoaded(key, decoded) => {
                self.catalog_thumbs_pending.remove(&key);
                if let Some(d) = decoded {
                    self.insert_catalog_thumb(
                        key,
                        iced_image::Handle::from_rgba(d.width, d.height, d.rgba),
                    );
                }
                Task::none()
            }
            Message::LocalThumbLoaded(id, decoded) => {
                self.local_thumbs_pending.remove(&id);
                if let Some(d) = decoded {
                    self.local_thumbs
                        .insert(id, iced_image::Handle::from_rgba(d.width, d.height, d.rgba));
                }
                Task::none()
            }
            Message::CatalogDownloadAndApply(entry) => {
                self.catalog_downloading_id = Some(entry.id.clone());
                self.last_message = format!("Downloading '{}'...", entry.title);
                let accent = entry.accent_rgb;
                let client_opt = self.catalog_client.clone();
                Task::perform(
                    async move {
                        let client = match client_opt {
                            Some(c) => c,
                            None => CatalogClient::new().map_err(|e| e.to_string())?,
                        };
                        let root = default_packages_dir();
                        let pkg = client
                            .download_to_package(&entry, &root)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok((pkg, accent))
                    },
                    Message::CatalogDownloaded,
                )
            }
            Message::CatalogDownloaded(res) => {
                self.catalog_downloading_id = None;
                match res {
                    Ok((pkg, accent)) => {
                        let item = self.library.upsert_package(&pkg, accent);
                        self.last_message = format!("Installed & applied '{}'", item.title);
                        let target = self.selected_target.clone();
                        let pkg_dir = pkg.root_dir.to_string_lossy().to_string();
                        Task::batch([
                            self.save_library_task(),
                            self.load_missing_local_thumbs_task(),
                            self.send_command_task(Request::ApplyPackage {
                                package_dir: pkg_dir,
                                target,
                            }),
                        ])
                    }
                    Err(err) => {
                        self.last_message = format!("Download failed: {err}");
                        Task::none()
                    }
                }
            }
            Message::CheckForUpdates => {
                if self.update_checking || self.update_installing {
                    return Task::none();
                }
                self.update_checking = true;
                self.update_status = "Checking GitHub Releases...".into();
                Task::perform(
                    async move {
                        let client = UpdateClient::new().map_err(|e| e.to_string())?;
                        client
                            .check_latest(env!("CARGO_PKG_VERSION"), DEFAULT_GITHUB_REPO)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::UpdateCheckFinished,
                )
            }
            Message::StartupUpdateCheckFinished(res) => {
                if let Ok(check) = res {
                    self.install_mode = check.install_mode;
                    if check.update_available {
                        self.update_status = format!(
                            "Update available: v{} ({})",
                            check.latest_version, check.install_mode
                        );
                        self.available_update = Some(check);
                    } else {
                        self.update_status = format!("Up to date (v{})", check.latest_version);
                    }
                }
                Task::none()
            }
            Message::UpdateCheckFinished(res) => {
                self.update_checking = false;
                match res {
                    Ok(check) => {
                        self.install_mode = check.install_mode;
                        if check.update_available {
                            self.update_status = format!(
                                "Update available: v{} ({})",
                                check.latest_version, check.install_mode
                            );
                            self.available_update = Some(check);
                        } else {
                            self.update_status =
                                format!("Up to date (latest v{})", check.latest_version);
                            self.available_update = None;
                        }
                    }
                    Err(err) => {
                        self.update_status = format!("Update check unavailable ({err})");
                    }
                }
                Task::none()
            }
            Message::InstallUpdate => {
                if self.update_installing {
                    return Task::none();
                }
                let Some(check) = self.available_update.clone() else {
                    return Task::none();
                };
                self.update_installing = true;
                self.update_status = format!(
                    "Downloading & verifying v{} ({})...",
                    check.latest_version, check.install_mode
                );
                let pipe = self.pipe_name.clone();
                let ipc = self.ipc_client.clone();
                Task::perform(
                    async move {
                        let client = UpdateClient::new().map_err(|e| e.to_string())?;
                        let verified = client
                            .download_and_verify(&check, &default_update_staging_dir())
                            .await
                            .map_err(|e| e.to_string())?;

                        // Stop running daemon so files aren't locked during upgrade.
                        let was_daemon_running = ipc.send_request(Request::Shutdown).await.is_ok();
                        if was_daemon_running {
                            tokio::time::sleep(Duration::from_millis(350)).await;
                        }

                        let outcome =
                            tokio::task::spawn_blocking(move || apply_verified_update(&verified))
                                .await
                                .map_err(|e| format!("updater worker panicked: {e}"))?
                                .map_err(|e| e.to_string())?;

                        if matches!(outcome, UpdateApplyOutcome::PortableReplaced { .. })
                            && was_daemon_running
                        {
                            let _ = spawn_daemon_process(&pipe);
                        }

                        Ok(outcome)
                    },
                    Message::UpdateInstallFinished,
                )
            }
            Message::UpdateInstallFinished(res) => {
                self.update_installing = false;
                match res {
                    Ok(UpdateApplyOutcome::InstallerLaunched { version, mode, .. }) => {
                        self.update_status =
                            format!("Launched {mode} installer for v{version}; exiting...");
                        iced::exit()
                    }
                    Ok(UpdateApplyOutcome::PortableReplaced { version, .. }) => {
                        self.update_status = format!("Updated to v{version}; restarting...");
                        crate::request_restart_after_exit();
                        iced::exit()
                    }
                    Err(err) => {
                        self.update_status = format!("Update failed: {err}");
                        self.last_message = format!("Update failed: {err}");
                        Task::none()
                    }
                }
            }
            Message::HudQueryChanged(q) => {
                self.hud_query = q;
                self.hud_selected = 0;
                screens::hud::reveal(0, 0)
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
                if self.main_window_id().is_none() {
                    self.exit_after_command = true;
                }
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
                    keyboard::Key::Named(direction @ (Named::ArrowDown | Named::ArrowUp))
                        if count > 0 =>
                    {
                        let step = if direction == Named::ArrowDown {
                            1
                        } else {
                            count - 1
                        };
                        self.hud_selected = (self.hud_selected + step) % count;
                        screens::hud::reveal(self.hud_selected, count)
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
        }
    }

    pub fn view(&self, window_id: window::Id) -> Element<'_, Message> {
        match self.windows.get(&window_id) {
            Some(WindowKind::QuickSwitcherHud) => {
                let items = self.hud_items();
                screens::hud::view(
                    &items,
                    &self.local_thumbs,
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
            .status
            .as_ref()
            .map(|s| s.hotkey_label.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Ctrl+Alt+Space");

        let startup_status = self
            .status
            .as_ref()
            .map(|s| &s.startup)
            .unwrap_or(&self.local_startup);

        let titlebar = self.view_titlebar();
        let sidebar = self.view_sidebar(hotkey_label);

        let screen: Element<'_, Message> = match self.active_tab {
            NavTab::Library => screens::library::view(
                &self.library,
                self.status.as_ref(),
                &self.local_thumbs,
                self.filter,
                &self.search_query,
                &self.selected_target,
            ),
            NavTab::Favorites => screens::library::view(
                &self.library,
                self.status.as_ref(),
                &self.local_thumbs,
                LibraryFilter::Favorites,
                &self.search_query,
                &self.selected_target,
            ),
            NavTab::Discover => screens::discover::view(
                self.catalog_source,
                &self.catalog_query,
                self.catalog_page,
                &self.catalog_entries,
                &self.catalog_thumbs,
                self.catalog_loading,
                self.catalog_downloading_id.as_deref(),
                self.catalog_error.as_deref(),
                screens::library::display_picker(self.status.as_ref(), &self.selected_target),
            ),
            NavTab::Monitors => {
                screens::monitors::view(self.status.as_ref(), &self.selected_target, &self.library)
            }
            NavTab::Settings => screens::settings::view(
                self.status.as_ref(),
                startup_status,
                &self.pipe_name,
                hotkey_label,
                self.theme_choice,
                self.video_fit,
                self.fps_slider,
                self.volume_slider,
                self.install_mode,
                &self.update_status,
                self.available_update.as_ref(),
                self.update_checking,
                self.update_installing,
            ),
        };

        let content = container(screen)
            .padding(Padding {
                top: 18.0,
                right: 14.0,
                bottom: 18.0,
                left: 24.0,
            })
            .width(Length::Fill)
            .height(Length::Fill);

        let body = row![sidebar, content]
            .width(Length::Fill)
            .height(Length::Fill);

        let shell = container(column![titlebar, body].height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(style::window_frame(self.main_maximized));

        if self.main_maximized {
            shell.into()
        } else {
            stack![shell, self.view_resize_handles()].into()
        }
    }

    fn view_titlebar(&self) -> Element<'_, Message> {
        let (state, detail) = match self.status.as_ref() {
            Some(s) if s.paused => (
                "Paused".to_owned(),
                s.pause_reasons
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            Some(s) => (
                format!("Live  ·  {:.0} FPS  ·  {}", s.measured_fps, s.gpu_backend),
                format!("{}  ·  {}", s.gpu_adapter, s.topology),
            ),
            None if self.connecting => (
                "Connecting…".to_owned(),
                "Waiting for the wallpaper engine".to_owned(),
            ),
            None => (
                "Offline".to_owned(),
                "Start the daemon to control playback".to_owned(),
            ),
        };

        let status = tooltip(
            row![
                container(Space::new(8, 8)).style(move |theme: &Theme| {
                    let p = theme.palette();
                    let color = match self.status.as_ref() {
                        None if self.connecting => style::muted_text_color(theme),
                        None => p.danger,
                        Some(s) if s.paused => style::STAR,
                        _ => p.success,
                    };
                    style::swatch_box(color)(theme)
                }),
                text(state)
                    .size(12)
                    .font(style::font_semibold())
                    .style(style::muted_text),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            container(text(detail).size(12))
                .padding([6, 10])
                .style(style::tooltip_box),
            tooltip::Position::Bottom,
        );

        let mut header = row![
            iced_image(self.app_icon_handle.clone())
                .width(26)
                .height(26),
            text("Vesper Engine").size(16).font(style::font_semibold()),
            Space::with_width(18),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .height(Length::Fill)
        .padding([0, 18])
        .width(Length::Fill);
        if !self.last_message.is_empty() {
            header = header.push(tooltip(
                crate::widgets::single_line(self.last_message.as_str(), 12., style::UI_FONT, true),
                container(text(&self.last_message).size(12))
                    .max_width(440)
                    .padding([6, 10])
                    .style(style::tooltip_box),
                tooltip::Position::Bottom,
            ));
        } else {
            header = header.push(Space::with_width(Length::Fill));
        }
        let drag_zone = mouse_area(header)
            .on_press(Message::DragWindow)
            .on_right_press(Message::ShowSystemMenu);

        let update = self
            .available_update
            .as_ref()
            .filter(|u| u.update_available)
            .map(|u| {
                button(
                    text(format!("Update v{}", u.latest_version))
                        .size(12)
                        .font(style::font_semibold()),
                )
                .padding([5, 10])
                .style(style::primary_button)
                .on_press(Message::SelectTab(NavTab::Settings))
            });

        let win_controls = row![
            tooltip(
                button(icon(IconKind::Minimize, 13.0, IconColor::Muted))
                    .padding(Padding::from([8, 11]))
                    .style(style::window_control_button)
                    .on_press(Message::MinimizeWindow),
                container(text("Minimize").size(11))
                    .padding(Padding::from([4, 8]))
                    .style(style::tooltip_box),
                tooltip::Position::Bottom,
            ),
            tooltip(
                button(icon(
                    if self.main_maximized {
                        IconKind::Restore
                    } else {
                        IconKind::Maximize
                    },
                    13.0,
                    IconColor::Muted,
                ))
                .padding(Padding::from([8, 11]))
                .style(style::window_control_button)
                .on_press(Message::ToggleMaximizeWindow),
                container(
                    text(if self.main_maximized {
                        "Restore"
                    } else {
                        "Maximize"
                    })
                    .size(11)
                )
                .padding(Padding::from([4, 8]))
                .style(style::tooltip_box),
                tooltip::Position::Bottom,
            ),
            tooltip(
                button(icon(IconKind::Close, 13.0, IconColor::Muted))
                    .padding(Padding::from([8, 11]))
                    .style(style::window_close_button)
                    .on_press(Message::CloseMainWindow),
                container(
                    text(if self.daemon_online {
                        "Close Window (Daemon stays in tray)"
                    } else {
                        "Close Window"
                    })
                    .size(11),
                )
                .padding(Padding::from([4, 8]))
                .style(style::tooltip_box),
                tooltip::Position::Bottom,
            ),
        ]
        .spacing(2)
        .align_y(Alignment::Center);

        container(
            row![
                drag_zone,
                row![].push_maybe(update),
                Space::with_width(14),
                status,
                Space::with_width(22),
                win_controls,
                Space::with_width(10),
            ]
            .align_y(Alignment::Center)
            .height(Length::Fixed(48.0)),
        )
        .width(Length::Fill)
        .height(Length::Fixed(48.0))
        .style(style::titlebar_surface(self.main_maximized))
        .into()
    }

    /// Thin 5px perimeter resize zones so the frameless window resizes smoothly from any edge or corner.
    fn view_resize_handles(&self) -> Element<'_, Message> {
        const EDGE: f32 = 5.0;
        const CORNER: f32 = 10.0;

        let handle = |edge: ResizeEdge, w: Length, h: Length, cursor: mouse::Interaction| {
            mouse_area(Space::new(w, h))
                .on_press(Message::ResizeWindow(edge))
                .interaction(cursor)
        };

        let top_row = row![
            handle(
                ResizeEdge::NorthWest,
                Length::Fixed(CORNER),
                Length::Fixed(EDGE),
                mouse::Interaction::ResizingDiagonallyDown,
            ),
            handle(
                ResizeEdge::North,
                Length::Fill,
                Length::Fixed(EDGE),
                mouse::Interaction::ResizingVertically,
            ),
            handle(
                ResizeEdge::NorthEast,
                Length::Fixed(CORNER),
                Length::Fixed(EDGE),
                mouse::Interaction::ResizingDiagonallyUp,
            ),
        ];

        let mid_row = row![
            handle(
                ResizeEdge::West,
                Length::Fixed(EDGE),
                Length::Fill,
                mouse::Interaction::ResizingHorizontally,
            ),
            Space::new(Length::Fill, Length::Fill),
            handle(
                ResizeEdge::East,
                Length::Fixed(EDGE),
                Length::Fill,
                mouse::Interaction::ResizingHorizontally,
            ),
        ]
        .height(Length::Fill);

        let bottom_row = row![
            handle(
                ResizeEdge::SouthWest,
                Length::Fixed(CORNER),
                Length::Fixed(EDGE),
                mouse::Interaction::ResizingDiagonallyUp,
            ),
            handle(
                ResizeEdge::South,
                Length::Fill,
                Length::Fixed(EDGE),
                mouse::Interaction::ResizingVertically,
            ),
            handle(
                ResizeEdge::SouthEast,
                Length::Fixed(CORNER),
                Length::Fixed(EDGE),
                mouse::Interaction::ResizingDiagonallyDown,
            ),
        ];

        column![top_row, mid_row, bottom_row]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_sidebar<'a>(&'a self, hotkey_label: &'a str) -> Element<'a, Message> {
        let fav_count = self.library.items.iter().filter(|i| i.favorite).count();
        let total_count = self.library.items.len();
        let mon_count = self.status.as_ref().map(|s| s.monitors.len()).unwrap_or(0);

        let nav_btn = |ic: IconKind, label: &'static str, count: Option<usize>, tab: NavTab| {
            let active = self.active_tab == tab;
            let icon_col = if active {
                IconColor::Primary
            } else {
                IconColor::Muted
            };
            let mut inner = row![
                icon(ic, 18.0, icon_col),
                text(label).size(14).font(if active {
                    style::font_semibold()
                } else {
                    style::font_medium()
                }),
                Space::with_width(Length::Fill),
            ]
            .spacing(11)
            .height(Length::Fill)
            .align_y(Alignment::Center);

            if let Some(n) = count {
                inner = inner.push(
                    container(text(n.to_string()).size(11).font(style::font_semibold()))
                        .padding(Padding::from([2, 7]))
                        .style(style::count_badge(active)),
                );
            }

            button(inner)
                .width(Length::Fill)
                .padding(Padding::from([0, 12]))
                .height(40)
                .style(style::nav_button(active))
                .on_press(Message::SelectTab(tab))
        };

        let section = |name: &'static str| {
            container(
                text(name)
                    .size(11)
                    .font(style::font_semibold())
                    .style(style::muted_text),
            )
            .padding([2, 12])
        };
        let nav = column![
            section("COLLECTION"),
            nav_btn(
                IconKind::Grid,
                "Library",
                Some(total_count),
                NavTab::Library
            ),
            nav_btn(
                IconKind::StarOutline,
                "Favorites",
                Some(fav_count),
                NavTab::Favorites
            ),
            nav_btn(IconKind::Compass, "Discover", None, NavTab::Discover),
            Space::with_height(10),
            section("SYSTEM"),
            nav_btn(
                IconKind::Monitor,
                "Displays",
                self.status.as_ref().map(|_| mon_count),
                NavTab::Monitors
            ),
            nav_btn(IconKind::Sliders, "Settings", None, NavTab::Settings),
        ]
        .spacing(4);

        let switcher = button(
            row![
                text("Quick Switcher").size(12).font(style::font_semibold()),
                Space::with_width(Length::Fill),
                text(hotkey_label)
                    .size(11)
                    .style(style::muted_text)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([10, 9])
        .style(style::subtle_button)
        .on_press(Message::ToggleHud);

        container(
            column![
                nav,
                Space::with_height(Length::Fill),
                self.playback(),
                switcher
            ]
            .spacing(10)
            .padding([16, 12]),
        )
        .width(212)
        .height(Length::Fill)
        .style(style::sidebar_surface(self.main_maximized))
        .into()
    }

    fn playback(&self) -> Element<'_, Message> {
        let Some(status) = &self.status else {
            if self.connecting {
                return Space::new(0, 0).into();
            }
            return container(
                column![
                    text("Playback offline")
                        .size(14)
                        .font(style::font_semibold()),
                    text("Start the daemon to apply wallpapers.")
                        .size(12)
                        .style(style::muted_text),
                    button(text("Start daemon").size(13).font(style::font_semibold()))
                        .padding([7, 12])
                        .style(style::apply_button)
                        .on_press(Message::StartDaemon),
                ]
                .spacing(9),
            )
            .padding(14)
            .width(Length::Fill)
            .style(style::card(false))
            .into();
        };

        let mut assignments = crate::library::target_assignments(status, &self.selected_target);
        let assignment = assignments.next();
        let is_mixed =
            assignment.is_some_and(|first| assignments.any(|a| a.source != first.source));
        let item = assignment.and_then(|a| {
            self.library
                .items
                .iter()
                .find(|i| i.matches_source(&a.source))
        });
        let name = item
            .map(|i| i.title.clone())
            .or_else(|| assignment.map(|a| a.source.label()))
            .unwrap_or_else(|| "No wallpaper".into());

        let mut panel = column![];
        let caption = container(crate::widgets::single_line(
            name,
            14.,
            style::font_semibold(),
            false,
        ))
        .width(Length::Fill);
        if let Some(item) = item {
            let media = preview(item, self.local_thumbs.get(&item.id), Length::Fill, 88.);
            let overlay = container(caption)
                .padding(10)
                .align_bottom(88)
                .style(style::scene_scrim);
            panel = panel.push(rounded_top(stack![media, overlay].into(), 88., true));
        } else {
            panel = panel.push(caption.padding([8, 10]));
        }
        let control = |kind, label: &'static str, message| {
            tooltip(
                button(icon(kind, 16., IconColor::Text))
                    .padding(7)
                    .style(style::window_control_button)
                    .on_press(message),
                container(text(label).size(12))
                    .padding([5, 9])
                    .style(style::tooltip_box),
                tooltip::Position::Top,
            )
        };
        let (symbol, label) = if status.paused {
            (IconKind::Play, "Resume")
        } else {
            (IconKind::Pause, "Pause")
        };
        let controls = row![
            container(Space::new(8, 8)).style(style::swatch_box(Color::from_rgb8(
                status.palette.accent_rgb[0],
                status.palette.accent_rgb[1],
                status.palette.accent_rgb[2]
            ))),
            text(if status.paused {
                "Paused".to_string()
            } else if is_mixed {
                assignment
                    .and_then(|a| status.monitors.iter().position(|m| m.id == a.monitor_id))
                    .map(|idx| format!("Display {}", idx + 1))
                    .unwrap_or_else(|| "Now playing".into())
            } else if assignment.is_none() {
                "Idle".into()
            } else {
                "Now playing".into()
            })
            .size(12)
            .style(style::muted_text),
            Space::with_width(Length::Fill),
            control(symbol, label, Message::TogglePause),
            control(IconKind::Next, "Next wallpaper", Message::NextWallpaper),
        ]
        .spacing(5)
        .align_y(Alignment::Center)
        .padding([5, 9]);
        container(panel.push(controls))
            .width(Length::Fill)
            .style(style::media_card(false))
            .into()
    }
}
