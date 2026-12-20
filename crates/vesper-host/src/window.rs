use std::cell::RefCell;
use std::num::NonZeroIsize;
use std::sync::Once;

use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
    RawWindowHandle, Win32WindowHandle, WindowHandle, WindowsDisplayHandle,
};
use tracing::{debug, info, warn};
use vesper_protocol::{HostMode, MonitorId, MonitorInfo, TopologyKind};
use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
    UnregisterPowerSettingNotification,
};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_OWNDC, CS_VREDRAW, CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW,
    DestroyWindow, DispatchMessageW, GWL_STYLE, GetClientRect, GetWindowLongPtrW, IsWindow, MSG,
    PBT_APMPOWERSTATUSCHANGE, PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE,
    PM_REMOVE, PeekMessageW, RegisterClassExW, RegisterWindowMessageW, SW_SHOWNOACTIVATE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SetParent, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TranslateMessage, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE,
    WM_DPICHANGED, WM_POWERBROADCAST, WM_SIZE, WM_WTSSESSION_CHANGE, WNDCLASSEXW, WS_CAPTION,
    WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_OVERLAPPEDWINDOW, WS_POPUP, WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE, WTS_CONSOLE_CONNECT,
    WTS_CONSOLE_DISCONNECT, WTS_REMOTE_CONNECT, WTS_REMOTE_DISCONNECT, WTS_SESSION_LOCK,
    WTS_SESSION_UNLOCK,
};
use windows::core::{PCWSTR, w};

use crate::HostError;
use crate::dpi::enable_per_monitor_v2_dpi;
use crate::monitor::enumerate_monitors;
use crate::workerw::{
    DesktopAttachment, DesktopProbeReport, refresh_desktop_background, resolve_desktop_attachment,
};

const SURFACE_CLASS_NAME: PCWSTR = w!("VesperDesktopSurfaceWindow");
const COORDINATOR_CLASS_NAME: PCWSTR = w!("VesperDesktopCoordinatorWindow");

static REGISTER_CLASSES: Once = Once::new();

thread_local! {
    static PENDING_EVENTS: RefCell<Vec<HostEvent>> = const { RefCell::new(Vec::new()) };
    static TASKBAR_CREATED_MSG: RefCell<u32> = const { RefCell::new(0) };
}

/// Configuration for `--windowed` preview mode.
#[derive(Debug, Clone, Copy)]
pub struct WindowedConfig {
    pub width: u32,
    pub height: u32,
}

impl Default for WindowedConfig {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
        }
    }
}

/// Events emitted by the Win32 message pump to the daemon main loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostEvent {
    /// Display configuration changed (hotplug, resolution, arrangement, or DPI change).
    DisplayChanged,
    /// Explorer shell restarted (`TaskbarCreated`); desktop surfaces must be re-attached.
    ExplorerRestarted,
    /// Interactive Windows session locked or disconnected (`WTS_SESSION_LOCK` / disconnect).
    SessionLocked,
    /// Interactive Windows session unlocked or reconnected (`WTS_SESSION_UNLOCK` / connect).
    SessionUnlocked,
    /// Console display power state changed (`GUID_CONSOLE_DISPLAY_STATE`: 0=off, 1=on, 2=dimmed).
    DisplayPowerChanged { on: bool },
    /// AC/battery power status or suspend/resume state changed (`WM_POWERBROADCAST`).
    PowerStatusChanged,
    /// A windowed preview surface was resized.
    WindowResized {
        hwnd: isize,
        width: u32,
        height: u32,
    },
    /// User closed a windowed preview window.
    CloseRequested,
}

/// One Win32 host window corresponding to a display (or preview window).
///
/// Implements `HasWindowHandle` and `HasDisplayHandle` so `wgpu` can create a swapchain surface
/// directly on this HWND.
pub struct HostSurfaceWindow {
    monitor: MonitorInfo,
    hwnd: HWND,
    hinstance: HINSTANCE,
    width: u32,
    height: u32,
}

impl HostSurfaceWindow {
    pub fn monitor(&self) -> &MonitorInfo {
        &self.monitor
    }

    pub fn monitor_id(&self) -> &MonitorId {
        &self.monitor.id
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn hwnd_raw(&self) -> isize {
        self.hwnd.0 as isize
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width.max(1), self.height.max(1))
    }

    pub fn update_size(&mut self, width: u32, height: u32) {
        self.width = width.max(1);
        self.height = height.max(1);
    }

    /// Re-query the actual Win32 client area dimensions in physical pixels.
    pub fn refresh_client_size(&mut self) -> (u32, u32) {
        let mut rect = RECT::default();
        if unsafe { GetClientRect(self.hwnd, &mut rect) }.is_ok() {
            let w = (rect.right - rect.left).max(1) as u32;
            let h = (rect.bottom - rect.top).max(1) as u32;
            self.width = w;
            self.height = h;
        }
        (self.width, self.height)
    }

    /// Re-attach this window to a newly resolved Explorer desktop attachment (e.g., after Explorer restart).
    pub fn attach_to_desktop(&mut self, attachment: &DesktopAttachment) -> Result<(), HostError> {
        let mut origin = POINT {
            x: self.monitor.bounds.x,
            y: self.monitor.bounds.y,
        };
        let _ = unsafe { ScreenToClient(attachment.parent, &mut origin) };

        // Per Microsoft's SetParent documentation: clear WS_POPUP and set WS_CHILD before parenting.
        let style = unsafe { GetWindowLongPtrW(self.hwnd, GWL_STYLE) } as u32;
        let new_style = (style & !WS_POPUP.0) | WS_CHILD.0 | WS_CLIPSIBLINGS.0 | WS_CLIPCHILDREN.0;
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, new_style as isize);
        }

        unsafe { SetParent(self.hwnd, Some(attachment.parent)) }.map_err(|source| {
            HostError::Win32 {
                context: "SetParent",
                source,
            }
        })?;

        let mut flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED;
        if attachment.insert_after.is_none() {
            flags |= SWP_NOZORDER;
        }

        unsafe {
            SetWindowPos(
                self.hwnd,
                attachment.insert_after,
                origin.x,
                origin.y,
                self.monitor.bounds.width as i32,
                self.monitor.bounds.height as i32,
                flags,
            )
        }
        .map_err(|source| HostError::Win32 {
            context: "SetWindowPos",
            source,
        })?;

        let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        self.refresh_client_size();
        Ok(())
    }
}

impl Drop for HostSurfaceWindow {
    fn drop(&mut self) {
        if unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

impl HasWindowHandle for HostSurfaceWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let hwnd = NonZeroIsize::new(self.hwnd.0 as isize).ok_or(HandleError::Unavailable)?;
        let mut handle = Win32WindowHandle::new(hwnd);
        handle.hinstance = NonZeroIsize::new(self.hinstance.0 as isize);
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
    }
}

impl HasDisplayHandle for HostSurfaceWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        let handle = WindowsDisplayHandle::new();
        Ok(unsafe { DisplayHandle::borrow_raw(RawDisplayHandle::Windows(handle)) })
    }
}

/// Manages all desktop wallpaper surface windows and the hidden top-level coordinator window
/// that receives `WM_DISPLAYCHANGE` and `TaskbarCreated` broadcasts.
pub struct DesktopHost {
    mode: HostMode,
    hinstance: HINSTANCE,
    coordinator_hwnd: HWND,
    wts_registered: bool,
    display_power_notify: Option<HPOWERNOTIFY>,
    attachment: Option<DesktopAttachment>,
    topology: TopologyKind,
    monitors: Vec<MonitorInfo>,
    windows: Vec<HostSurfaceWindow>,
    windowed_config: WindowedConfig,
}

impl DesktopHost {
    /// Initialize the desktop host in desktop-attachment mode (or fall back gracefully to
    /// `HostMode::FallbackStatic` if the Explorer hierarchy cannot be validated).
    pub fn new_desktop() -> Result<(Self, Option<DesktopProbeReport>), HostError> {
        enable_per_monitor_v2_dpi();
        let hinstance = current_hinstance()?;
        register_window_classes(hinstance)?;
        let coordinator_hwnd = create_coordinator_window(hinstance)?;
        let (wts_registered, display_power_notify) =
            register_coordinator_notifications(coordinator_hwnd);
        let monitors = enumerate_monitors()?;

        match resolve_desktop_attachment_with_startup_retry(10, std::time::Duration::from_millis(350)) {
            Ok((attachment, report)) => {
                let mut windows = Vec::with_capacity(monitors.len());
                for monitor in &monitors {
                    let mut win = create_desktop_surface_window(hinstance, monitor)?;
                    win.attach_to_desktop(&attachment)?;
                    info!(
                        monitor = %monitor.id,
                        width = monitor.bounds.width,
                        height = monitor.bounds.height,
                        x = monitor.bounds.x,
                        y = monitor.bounds.y,
                        dpi = monitor.dpi_x,
                        "attached desktop wallpaper surface"
                    );
                    windows.push(win);
                }

                Ok((
                    Self {
                        mode: HostMode::Desktop,
                        hinstance,
                        coordinator_hwnd,
                        wts_registered,
                        display_power_notify,
                        attachment: Some(attachment),
                        topology: attachment.topology,
                        monitors,
                        windows,
                        windowed_config: WindowedConfig::default(),
                    },
                    Some(report),
                ))
            }
            Err(err) => {
                warn!(
                    error = %err,
                    "desktop topology validation failed; falling back to native static wallpaper"
                );
                Ok((
                    Self {
                        mode: HostMode::FallbackStatic,
                        hinstance,
                        coordinator_hwnd,
                        wts_registered,
                        display_power_notify,
                        attachment: None,
                        topology: TopologyKind::Unsupported,
                        monitors,
                        windows: Vec::new(),
                        windowed_config: WindowedConfig::default(),
                    },
                    None,
                ))
            }
        }
    }

    /// Initialize the host in standalone preview window mode (`--windowed`).
    pub fn new_windowed(config: WindowedConfig) -> Result<Self, HostError> {
        enable_per_monitor_v2_dpi();
        let hinstance = current_hinstance()?;
        register_window_classes(hinstance)?;
        let coordinator_hwnd = create_coordinator_window(hinstance)?;
        let (wts_registered, display_power_notify) =
            register_coordinator_notifications(coordinator_hwnd);
        let monitors = enumerate_monitors()?;
        let primary = monitors
            .first()
            .cloned()
            .ok_or(HostError::NoMonitorsFound)?;

        let win = create_preview_window(hinstance, &primary, config)?;
        info!(
            monitor = %primary.id,
            width = win.width,
            height = win.height,
            "created standalone preview window"
        );

        Ok(Self {
            mode: HostMode::Windowed,
            hinstance,
            coordinator_hwnd,
            wts_registered,
            display_power_notify,
            attachment: None,
            topology: TopologyKind::Unsupported,
            monitors,
            windows: vec![win],
            windowed_config: config,
        })
    }

    pub fn mode(&self) -> HostMode {
        self.mode
    }

    pub fn topology(&self) -> TopologyKind {
        self.topology
    }

    pub fn monitors(&self) -> &[MonitorInfo] {
        &self.monitors
    }

    pub fn windows(&self) -> &[HostSurfaceWindow] {
        &self.windows
    }

    pub fn windows_mut(&mut self) -> &mut [HostSurfaceWindow] {
        &mut self.windows
    }

    /// Re-enumerate displays and rebuild desktop surface windows.
    ///
    /// Called after `WM_DISPLAYCHANGE` or Explorer restart (`TaskbarCreated`).
    pub fn rebuild_surfaces(&mut self) -> Result<(), HostError> {
        self.monitors = enumerate_monitors()?;

        match self.mode {
            HostMode::Desktop | HostMode::FallbackStatic => {
                // Drop existing windows first so old HWNDs are released before re-parenting.
                self.windows.clear();

                // Bounded retry (up to 3 attempts) because Explorer may still be initializing Progman
                // immediately after TaskbarCreated.
                let mut last_err = None;
                for attempt in 1..=3 {
                    match resolve_desktop_attachment() {
                        Ok((attachment, _)) => {
                            let mut rebuilt = Vec::with_capacity(self.monitors.len());
                            for monitor in &self.monitors {
                                let mut win =
                                    create_desktop_surface_window(self.hinstance, monitor)?;
                                win.attach_to_desktop(&attachment)?;
                                rebuilt.push(win);
                            }
                            self.attachment = Some(attachment);
                            self.topology = attachment.topology;
                            self.mode = HostMode::Desktop;
                            self.windows = rebuilt;
                            info!(
                                attempt,
                                monitors = self.windows.len(),
                                "rebuilt desktop wallpaper surfaces"
                            );
                            return Ok(());
                        }
                        Err(err) => {
                            warn!(attempt, error = %err, "desktop re-attachment attempt failed");
                            last_err = Some(err);
                            std::thread::sleep(std::time::Duration::from_millis(250));
                        }
                    }
                }

                self.attachment = None;
                self.topology = TopologyKind::Unsupported;
                self.mode = HostMode::FallbackStatic;
                Err(last_err.unwrap_or_else(|| HostError::UnsupportedTopology {
                    reason: "failed to re-acquire desktop attachment".into(),
                }))
            }
            HostMode::Windowed => {
                // In windowed preview mode keep the existing preview window, just refresh monitor list.
                let _ = self.windowed_config;
                Ok(())
            }
        }
    }

    /// Drain all pending Win32 messages on the current thread without blocking.
    pub fn poll_events(&self) -> Vec<HostEvent> {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        PENDING_EVENTS.with(|cell| {
            let mut events = cell.borrow_mut();
            std::mem::take(&mut *events)
        })
    }
}

impl Drop for DesktopHost {
    fn drop(&mut self) {
        let was_desktop = self.mode == HostMode::Desktop;
        let attachment = self.attachment;
        self.windows.clear();
        if let Some(notify) = self.display_power_notify.take() {
            let _ = unsafe { UnregisterPowerSettingNotification(notify) };
        }
        if self.wts_registered && unsafe { IsWindow(Some(self.coordinator_hwnd)) }.as_bool() {
            let _ = unsafe { WTSUnRegisterSessionNotification(self.coordinator_hwnd) };
        }
        if unsafe { IsWindow(Some(self.coordinator_hwnd)) }.as_bool() {
            let _ = unsafe { DestroyWindow(self.coordinator_hwnd) };
        }
        if was_desktop {
            refresh_desktop_background(attachment.as_ref());
        }
    }
}

fn resolve_desktop_attachment_with_startup_retry(
    max_attempts: usize,
    retry_delay: std::time::Duration,
) -> Result<(DesktopAttachment, DesktopProbeReport), HostError> {
    let attempts = max_attempts.max(1);
    let mut last_err = None;
    for attempt in 1..=attempts {
        match resolve_desktop_attachment() {
            Ok(res) => {
                if attempt > 1 {
                    info!(attempt, "desktop shell became ready after startup retry");
                }
                return Ok(res);
            }
            Err(err) => {
                if attempt < attempts {
                    debug!(
                        attempt,
                        max_attempts = attempts,
                        error = %err,
                        "desktop shell not ready yet; retrying attachment"
                    );
                    std::thread::sleep(retry_delay);
                }
                last_err = Some(err);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| HostError::UnsupportedTopology {
        reason: "desktop shell topology could not be validated".into(),
    }))
}

fn register_coordinator_notifications(hwnd: HWND) -> (bool, Option<HPOWERNOTIFY>) {
    let wts_ok = match unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) } {
        Ok(()) => {
            debug!("registered WTS session lock/unlock notifications");
            true
        }
        Err(err) => {
            warn!(error = %err, "WTSRegisterSessionNotification failed (session lock detection disabled)");
            false
        }
    };

    let power_notify = match unsafe {
        RegisterPowerSettingNotification(
            HANDLE(hwnd.0),
            &GUID_CONSOLE_DISPLAY_STATE,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
    } {
        Ok(handle) => {
            debug!("registered console display power state notifications");
            Some(handle)
        }
        Err(err) => {
            warn!(error = %err, "RegisterPowerSettingNotification failed");
            None
        }
    };

    (wts_ok, power_notify)
}

fn current_hinstance() -> Result<HINSTANCE, HostError> {
    let module = unsafe { GetModuleHandleW(None) }.map_err(|source| HostError::Win32 {
        context: "GetModuleHandleW",
        source,
    })?;
    Ok(HINSTANCE(module.0))
}

fn register_window_classes(hinstance: HINSTANCE) -> Result<(), HostError> {
    let mut reg_err: Option<HostError> = None;

    REGISTER_CLASSES.call_once(|| {
        let taskbar_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        TASKBAR_CREATED_MSG.with(|c| *c.borrow_mut() = taskbar_msg);
        debug!(taskbar_msg, "registered TaskbarCreated broadcast message");

        let surface_class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_OWNDC | CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(surface_wnd_proc),
            hInstance: hinstance,
            lpszClassName: SURFACE_CLASS_NAME,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&surface_class) } == 0 {
            reg_err = Some(HostError::Win32 {
                context: "RegisterClassExW(surface)",
                source: windows::core::Error::from_win32(),
            });
            return;
        }

        let coordinator_class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(coordinator_wnd_proc),
            hInstance: hinstance,
            lpszClassName: COORDINATOR_CLASS_NAME,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&coordinator_class) } == 0 {
            reg_err = Some(HostError::Win32 {
                context: "RegisterClassExW(coordinator)",
                source: windows::core::Error::from_win32(),
            });
        }
    });

    if let Some(err) = reg_err {
        return Err(err);
    }
    Ok(())
}

fn create_coordinator_window(hinstance: HINSTANCE) -> Result<HWND, HostError> {
    // Hidden top-level window (NOT HWND_MESSAGE) so it receives HWND_BROADCAST messages
    // such as TaskbarCreated and WM_DISPLAYCHANGE.
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            COORDINATOR_CLASS_NAME,
            w!("Vesper Desktop Coordinator"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .map_err(|source| HostError::Win32 {
        context: "CreateWindowExW(coordinator)",
        source,
    })
}

fn create_desktop_surface_window(
    hinstance: HINSTANCE,
    monitor: &MonitorInfo,
) -> Result<HostSurfaceWindow, HostError> {
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            SURFACE_CLASS_NAME,
            w!("Vesper Wallpaper Surface"),
            WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            monitor.bounds.x,
            monitor.bounds.y,
            monitor.bounds.width as i32,
            monitor.bounds.height as i32,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .map_err(|source| HostError::Win32 {
        context: "CreateWindowExW(desktop surface)",
        source,
    })?;

    Ok(HostSurfaceWindow {
        monitor: monitor.clone(),
        hwnd,
        hinstance,
        width: monitor.bounds.width.max(1),
        height: monitor.bounds.height.max(1),
    })
}

fn create_preview_window(
    hinstance: HINSTANCE,
    monitor: &MonitorInfo,
    config: WindowedConfig,
) -> Result<HostSurfaceWindow, HostError> {
    let x = monitor.work_area.x + ((monitor.work_area.width as i32 - config.width as i32) / 2).max(0);
    let y = monitor.work_area.y + ((monitor.work_area.height as i32 - config.height as i32) / 2).max(0);

    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            SURFACE_CLASS_NAME,
            w!("Vesper Engine — Preview"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME,
            x,
            y,
            config.width as i32,
            config.height as i32,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .map_err(|source| HostError::Win32 {
        context: "CreateWindowExW(preview)",
        source,
    })?;

    let mut win = HostSurfaceWindow {
        monitor: monitor.clone(),
        hwnd,
        hinstance,
        width: config.width.max(1),
        height: config.height.max(1),
    };
    win.refresh_client_size();
    Ok(win)
}

fn push_event(event: HostEvent) {
    PENDING_EVENTS.with(|cell| {
        cell.borrow_mut().push(event);
    });
}

unsafe extern "system" fn coordinator_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_msg = TASKBAR_CREATED_MSG.with(|c| *c.borrow());
    if taskbar_msg != 0 && msg == taskbar_msg {
        info!("received TaskbarCreated broadcast (Explorer restarted)");
        push_event(HostEvent::ExplorerRestarted);
        return LRESULT(0);
    }

    match msg {
        WM_DISPLAYCHANGE => {
            info!("received WM_DISPLAYCHANGE");
            push_event(HostEvent::DisplayChanged);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            info!("received WM_DPICHANGED");
            push_event(HostEvent::DisplayChanged);
            LRESULT(0)
        }
        WM_WTSSESSION_CHANGE => {
            let code = wparam.0 as u32;
            match code {
                WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => {
                    info!(code, "received session lock/disconnect notification");
                    push_event(HostEvent::SessionLocked);
                }
                WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => {
                    info!(code, "received session unlock/connect notification");
                    push_event(HostEvent::SessionUnlocked);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            let event = wparam.0 as u32;
            match event {
                PBT_APMPOWERSTATUSCHANGE | PBT_APMSUSPEND | PBT_APMRESUMEAUTOMATIC => {
                    debug!(event, "received WM_POWERBROADCAST status change");
                    push_event(HostEvent::PowerStatusChanged);
                }
                PBT_POWERSETTINGCHANGE => {
                    if lparam.0 != 0 {
                        let setting = unsafe { &*(lparam.0 as *const POWERBROADCAST_SETTING) };
                        if setting.PowerSetting == GUID_CONSOLE_DISPLAY_STATE
                            && setting.DataLength >= 4
                        {
                            let state = unsafe { *(setting.Data.as_ptr() as *const u32) };
                            // 0 = Off, 1 = On, 2 = Dimmed
                            let on = state != 0;
                            info!(display_state = state, on, "console display power state changed");
                            push_event(HostEvent::DisplayPowerChanged { on });
                        }
                    }
                }
                _ => {}
            }
            LRESULT(1)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn surface_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SIZE => {
            let width = (lparam.0 & 0xFFFF) as u32;
            let height = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if width > 0 && height > 0 {
                push_event(HostEvent::WindowResized {
                    hwnd: hwnd.0 as isize,
                    width,
                    height,
                });
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            push_event(HostEvent::CloseRequested);
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
