//! Security-hardened Edge WebView2 backend for interactive HTML/CSS/JS/WebGL wallpapers.
//!
//! Runs on a dedicated **STA COM thread** with a Win32 message pump (required by WebView2,
//! keeping it isolated from Media Foundation's MTA threads). Supports `TrySuspend`/`Resume`
//! when paused by fullscreen games, `SetIsMuted` for auto-mute, and strict security defaults.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use tracing::{debug, info, warn};
use vesper_protocol::MonitorId;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2_3, ICoreWebView2_8,
    ICoreWebView2Controller, ICoreWebView2Environment,
};
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    TrySuspendCompletedHandler,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, RECT};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, TranslateMessage,
};
use windows::core::{HSTRING, Interface, PCWSTR};

use crate::RenderError;

/// Normalize and validate a web wallpaper target (local `.html` path or `https://` URL).
///
/// Rejects unsafe schemes (`javascript:`, `data:`, `vbscript:`, etc.).
pub fn normalize_web_wallpaper_url(raw: &str) -> Result<String, RenderError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(RenderError::WebLoad {
            url: raw.to_string(),
            reason: "empty web wallpaper URL/path".into(),
        });
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://localhost") || lower.starts_with("http://127.0.0.1") {
        return Ok(trimmed.to_string());
    }
    if lower.starts_with("file:///") {
        return Ok(trimmed.to_string());
    }
    if lower.contains("://") && !lower.starts_with("file://") {
        return Err(RenderError::WebLoad {
            url: raw.to_string(),
            reason: "only local HTML files, https://, or localhost URLs are permitted".into(),
        });
    }

    let path = Path::new(trimmed);
    if !path.exists() {
        return Err(RenderError::WebLoad {
            url: raw.to_string(),
            reason: "local HTML wallpaper file does not exist".into(),
        });
    }
    let canon = std::fs::canonicalize(path).map_err(|e| RenderError::WebLoad {
        url: raw.to_string(),
        reason: e.to_string(),
    })?;
    let s = canon.to_string_lossy();
    let clean = s.strip_prefix(r"\\?\").unwrap_or(&s).replace('\\', "/");
    Ok(format!("file:///{clean}"))
}

enum WebCmd {
    Attach {
        monitor_id: MonitorId,
        parent_hwnd: isize,
        width: u32,
        height: u32,
        url: String,
        muted: bool,
        paused: bool,
    },
    Detach {
        monitor_id: MonitorId,
    },
    DetachAll,
    Resize {
        monitor_id: MonitorId,
        width: u32,
        height: u32,
    },
    SetPaused(bool),
    SetMuted(bool),
    Shutdown,
}

struct ActiveWebView {
    controller: ICoreWebView2Controller,
    per_source_muted: bool,
}

struct WebView2Runtime {
    tx: mpsc::Sender<WebCmd>,
    wake_event_raw: usize,
    thread: Option<JoinHandle<()>>,
}

impl WebView2Runtime {
    fn spawn(initial_global_muted: bool) -> Option<Self> {
        let wake_event = unsafe { CreateEventW(None, false, false, None) }.ok()?;
        let wake_event_raw = wake_event.0 as usize;
        let (tx, rx) = mpsc::channel::<WebCmd>();
        let thread = thread::Builder::new()
            .name("vesper-webview2-sta".into())
            .spawn(move || run_sta_loop(rx, wake_event_raw, initial_global_muted))
            .ok();
        if thread.is_none() {
            let _ = unsafe { CloseHandle(wake_event) };
            return None;
        }
        Some(Self {
            tx,
            wake_event_raw,
            thread,
        })
    }

    fn send(&self, cmd: WebCmd) {
        if self.tx.send(cmd).is_ok() {
            let _ = unsafe { SetEvent(HANDLE(self.wake_event_raw as *mut _)) };
        }
    }
}

impl Drop for WebView2Runtime {
    fn drop(&mut self) {
        self.send(WebCmd::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        let _ = unsafe { CloseHandle(HANDLE(self.wake_event_raw as *mut _)) };
    }
}

/// Manages embedded Edge WebView2 controllers across monitors on a lazily-spawned,
/// event-driven STA thread (`MsgWaitForMultipleObjectsEx` — zero idle CPU wakeups).
pub struct WebView2Manager {
    runtime: Option<WebView2Runtime>,
    global_muted: bool,
}

impl WebView2Manager {
    /// Create a lazy `WebView2Manager`. No STA thread is spawned until [`Self::attach`] is called.
    pub fn start() -> Self {
        Self {
            runtime: None,
            global_muted: true,
        }
    }

    pub fn is_started(&self) -> bool {
        self.runtime.is_some()
    }

    fn ensure_runtime(&mut self) -> Option<&WebView2Runtime> {
        if self.runtime.is_none() {
            self.runtime = WebView2Runtime::spawn(self.global_muted);
        }
        self.runtime.as_ref()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn attach(
        &mut self,
        monitor_id: MonitorId,
        parent_hwnd: isize,
        width: u32,
        height: u32,
        url: String,
        muted: bool,
        paused: bool,
    ) {
        if let Some(rt) = self.ensure_runtime() {
            rt.send(WebCmd::Attach {
                monitor_id,
                parent_hwnd,
                width,
                height,
                url,
                muted,
                paused,
            });
        }
    }

    pub fn detach(&mut self, monitor_id: &MonitorId) {
        if let Some(rt) = &self.runtime {
            rt.send(WebCmd::Detach {
                monitor_id: monitor_id.clone(),
            });
        }
    }

    pub fn detach_all(&mut self) {
        if let Some(rt) = &self.runtime {
            rt.send(WebCmd::DetachAll);
        }
    }

    pub fn resize(&mut self, monitor_id: &MonitorId, width: u32, height: u32) {
        if let Some(rt) = &self.runtime {
            rt.send(WebCmd::Resize {
                monitor_id: monitor_id.clone(),
                width,
                height,
            });
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        if let Some(rt) = &self.runtime {
            rt.send(WebCmd::SetPaused(paused));
        }
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.global_muted = muted;
        if let Some(rt) = &self.runtime {
            rt.send(WebCmd::SetMuted(muted));
        }
    }
}

fn run_sta_loop(rx: mpsc::Receiver<WebCmd>, wake_event_raw: usize, initial_global_muted: bool) {
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if hr.is_err() {
        warn!(hr = ?hr, "WebView2 STA CoInitializeEx failed");
        return;
    }

    let env_slot: Rc<RefCell<Option<ICoreWebView2Environment>>> = Rc::new(RefCell::new(None));
    let views: Rc<RefCell<HashMap<MonitorId, ActiveWebView>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let mut global_muted = initial_global_muted;
    let wake_handles = [HANDLE(wake_event_raw as *mut _)];

    loop {
        // Pump STA COM / WebView2 Win32 messages.
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        let mut should_exit = false;
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                WebCmd::Attach {
                    monitor_id,
                    parent_hwnd,
                    width,
                    height,
                    url,
                    muted,
                    paused,
                } => {
                    if let Some(old) = views.borrow_mut().remove(&monitor_id) {
                        let _ = unsafe { old.controller.Close() };
                    }
                    let env_ref = env_slot.clone();
                    let views_ref = views.clone();
                    let effective_muted = global_muted || muted;
                    attach_webview(
                        env_ref,
                        views_ref,
                        monitor_id,
                        HWND(parent_hwnd as *mut _),
                        width,
                        height,
                        url,
                        muted,
                        effective_muted,
                        paused,
                    );
                }
                WebCmd::Detach { monitor_id } => {
                    if let Some(old) = views.borrow_mut().remove(&monitor_id) {
                        let _ = unsafe { old.controller.Close() };
                    }
                }
                WebCmd::DetachAll => {
                    for (_, v) in views.borrow_mut().drain() {
                        let _ = unsafe { v.controller.Close() };
                    }
                }
                WebCmd::Resize {
                    monitor_id,
                    width,
                    height,
                } => {
                    if let Some(v) = views.borrow().get(&monitor_id) {
                        let bounds = RECT {
                            left: 0,
                            top: 0,
                            right: width as i32,
                            bottom: height as i32,
                        };
                        let _ = unsafe { v.controller.SetBounds(bounds) };
                    }
                }
                WebCmd::SetPaused(paused) => {
                    for v in views.borrow().values() {
                        apply_suspend_state(&v.controller, paused);
                    }
                }
                WebCmd::SetMuted(muted) => {
                    global_muted = muted;
                    for v in views.borrow().values() {
                        apply_mute_state(&v.controller, global_muted || v.per_source_muted);
                    }
                }
                WebCmd::Shutdown => {
                    should_exit = true;
                    break;
                }
            }
        }

        if should_exit {
            break;
        }

        // Sleep cleanly with 0 Hz CPU wakeups until either a Win32/COM message or WebCmd arrives.
        unsafe {
            let _ = MsgWaitForMultipleObjectsEx(
                Some(&wake_handles),
                INFINITE,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
        }
    }

    for (_, v) in views.borrow_mut().drain() {
        let _ = unsafe { v.controller.Close() };
    }
    debug!("WebView2 STA thread stopped cleanly");
}

#[allow(clippy::too_many_arguments)]
fn attach_webview(
    env_slot: Rc<RefCell<Option<ICoreWebView2Environment>>>,
    views: Rc<RefCell<HashMap<MonitorId, ActiveWebView>>>,
    monitor_id: MonitorId,
    parent_hwnd: HWND,
    width: u32,
    height: u32,
    url: String,
    per_source_muted: bool,
    effective_muted: bool,
    paused: bool,
) {
    if let Some(env) = env_slot.borrow().clone() {
        spawn_controller(
            env,
            views,
            monitor_id,
            parent_hwnd,
            width,
            height,
            url,
            per_source_muted,
            effective_muted,
            paused,
        );
        return;
    }

    let user_data_dir = dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("vesper-engine")
        .join("webview2");
    let _ = std::fs::create_dir_all(&user_data_dir);
    let user_data_h = HSTRING::from(user_data_dir.to_string_lossy().as_ref());

    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |res, env_opt| {
            if let Err(err) = res {
                warn!(error = %err, "WebView2 environment creation failed (is Edge WebView2 Runtime installed?)");
                return Ok(());
            }
            if let Some(env) = env_opt {
                *env_slot.borrow_mut() = Some(env.clone());
                spawn_controller(
                    env,
                    views.clone(),
                    monitor_id.clone(),
                    parent_hwnd,
                    width,
                    height,
                    url.clone(),
                    per_source_muted,
                    effective_muted,
                    paused,
                );
            }
            Ok(())
        },
    ));

    let res = unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            PCWSTR(user_data_h.as_ptr()),
            None,
            &handler,
        )
    };
    if let Err(err) = res {
        warn!(error = %err, "CreateCoreWebView2EnvironmentWithOptions failed");
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_controller(
    env: ICoreWebView2Environment,
    views: Rc<RefCell<HashMap<MonitorId, ActiveWebView>>>,
    monitor_id: MonitorId,
    parent_hwnd: HWND,
    width: u32,
    height: u32,
    url: String,
    per_source_muted: bool,
    effective_muted: bool,
    paused: bool,
) {
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
        move |res, ctrl_opt| {
            if let Err(err) = res {
                warn!(error = %err, monitor = %monitor_id, "WebView2 controller creation failed");
                return Ok(());
            }
            let Some(controller) = ctrl_opt else {
                return Ok(());
            };

            let bounds = RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            };
            unsafe {
                let _ = controller.SetBounds(bounds);
                let _ = controller.SetIsVisible(true);
            }

            if let Ok(webview) = unsafe { controller.CoreWebView2() } {
                // Hardened wallpaper defaults: disable DevTools, context menus, status bar, zoom, host objects.
                if let Ok(settings) = unsafe { webview.Settings() } {
                    unsafe {
                        let _ = settings.SetAreDevToolsEnabled(false);
                        let _ = settings.SetAreDefaultContextMenusEnabled(false);
                        let _ = settings.SetIsStatusBarEnabled(false);
                        let _ = settings.SetIsZoomControlEnabled(false);
                        let _ = settings.SetAreHostObjectsAllowed(false);
                        let _ = settings.SetIsWebMessageEnabled(false);
                    }
                }

                apply_mute_state(&controller, effective_muted);
                let url_h = HSTRING::from(url.as_str());
                if let Err(err) = unsafe { webview.Navigate(PCWSTR(url_h.as_ptr())) } {
                    warn!(error = %err, url = %url, "WebView2 Navigate failed");
                } else {
                    info!(monitor = %monitor_id, url = %url, "WebView2 interactive wallpaper loaded");
                }
            }

            if paused {
                apply_suspend_state(&controller, true);
            }

            if let Some(old) = views.borrow_mut().insert(
                monitor_id.clone(),
                ActiveWebView {
                    controller,
                    per_source_muted,
                },
            ) {
                let _ = unsafe { old.controller.Close() };
            }
            Ok(())
        },
    ));

    if let Err(err) = unsafe { env.CreateCoreWebView2Controller(parent_hwnd, &handler) } {
        warn!(error = %err, "CreateCoreWebView2Controller call failed");
    }
}

fn apply_suspend_state(controller: &ICoreWebView2Controller, paused: bool) {
    let Ok(webview) = (unsafe { controller.CoreWebView2() }) else {
        return;
    };
    let Ok(wv3) = webview.cast::<ICoreWebView2_3>() else {
        return;
    };
    if paused {
        let _ = unsafe { controller.SetIsVisible(false) };
        let cb = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
        let _ = unsafe { wv3.TrySuspend(&cb) };
    } else {
        let _ = unsafe { wv3.Resume() };
        let _ = unsafe { controller.SetIsVisible(true) };
    }
}

fn apply_mute_state(controller: &ICoreWebView2Controller, muted: bool) {
    let Ok(webview) = (unsafe { controller.CoreWebView2() }) else {
        return;
    };
    if let Ok(wv8) = webview.cast::<ICoreWebView2_8>() {
        let _ = unsafe { wv8.SetIsMuted(muted) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_web_schemes_and_accepts_https() {
        assert!(normalize_web_wallpaper_url("javascript:alert(1)").is_err());
        assert!(normalize_web_wallpaper_url("data:text/html,hi").is_err());
        assert!(normalize_web_wallpaper_url("https://example.com/shader.html").is_ok());
        assert!(normalize_web_wallpaper_url("http://127.0.0.1:8080/index.html").is_ok());
    }
}
