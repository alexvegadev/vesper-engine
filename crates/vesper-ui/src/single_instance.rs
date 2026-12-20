//! Per-pipe single-instance guard and local Named Pipe activation listener for `vesper-ui`.
//!
//! Ensures only one `vesper-ui.exe` runs per daemon pipe. Launching a second `vesper-ui.exe`
//! (or receiving a tray/hotkey signal from `vesper-daemon`) forwards `OpenMain`, `ToggleHud`,
//! or `Quit` to the running UI instance over `\\.\pipe\vesper-engine-ui-<pipe>`.

use std::fs::OpenOptions;
use std::io::Write;
use std::time::Duration;

use anyhow::{Context, Result};
use iced::futures::SinkExt;
use iced::{Subscription, stream};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::windows::named_pipe::ServerOptions;
use tracing::{debug, info, warn};
use vesper_protocol::{UiActivationCommand, decode_line, encode_line, ui_activation_pipe_path};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::HSTRING;

const ERROR_PIPE_BUSY: i32 = 231;

/// RAII mutex guard preventing duplicate `vesper-ui` instances for the same daemon pipe.
pub struct UiInstanceGuard {
    handle: HANDLE,
}

impl UiInstanceGuard {
    /// Acquire the per-pipe UI mutex.
    ///
    /// Returns:
    /// - `Ok(Some(guard))` if this process is the primary UI instance.
    /// - `Ok(None)` if another `vesper-ui` instance is already running (and was signaled with `cmd`).
    pub fn acquire_or_notify(pipe_name: &str, cmd: UiActivationCommand) -> Result<Option<Self>> {
        let sanitized: String = pipe_name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let mutex_name = HSTRING::from(format!(r"Local\VesperEngineUi_{sanitized}"));

        let handle =
            unsafe { CreateMutexW(None, false, &mutex_name) }.context("CreateMutexW failed")?;

        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            let _ = unsafe { CloseHandle(handle) };
            let _ = send_activation_sync(pipe_name, cmd);
            return Ok(None);
        }

        Ok(Some(Self { handle }))
    }
}

impl Drop for UiInstanceGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

fn send_activation_sync(pipe_name: &str, cmd: UiActivationCommand) -> bool {
    let pipe = ui_activation_pipe_path(pipe_name);
    let Ok(payload) = encode_line(&cmd) else {
        return false;
    };

    for attempt in 0..8 {
        match OpenOptions::new().read(true).write(true).open(&pipe) {
            Ok(mut file) => {
                if file.write_all(payload.as_bytes()).is_ok() && file.flush().is_ok() {
                    info!(pipe = %pipe, cmd = ?cmd, "forwarded activation to existing vesper-ui");
                    return true;
                }
                return false;
            }
            Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempt < 7 => {
                std::thread::sleep(Duration::from_millis(30));
            }
            Err(_) if attempt < 4 => {
                // Existing instance may still be initializing its activation pipe.
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => {
                warn!(pipe = %pipe, error = %err, "failed to reach existing vesper-ui instance");
                return false;
            }
        }
    }
    false
}

/// Event-driven `iced` subscription that listens on `\\.\pipe\vesper-engine-ui-<pipe>`
/// for activation commands from `vesper-daemon` or secondary `vesper-ui` launches.
pub fn activation_subscription(pipe_name: String) -> Subscription<UiActivationCommand> {
    let full_pipe = ui_activation_pipe_path(&pipe_name);
    Subscription::run_with_id(
        "vesper-ui-activation-pipe",
        stream::channel(16, move |mut output| async move {
            let mut server = {
                let mut created = None;
                for attempt in 0..5 {
                    match ServerOptions::new()
                        .first_pipe_instance(true)
                        .reject_remote_clients(true)
                        .create(&full_pipe)
                    {
                        Ok(s) => {
                            created = Some(s);
                            break;
                        }
                        Err(err) if attempt < 4 => {
                            debug!(attempt, error = %err, "waiting for previous UI activation pipe to close");
                            tokio::time::sleep(Duration::from_millis(80)).await;
                        }
                        Err(err) => {
                            warn!(pipe = %full_pipe, error = %err, "failed to create UI activation pipe");
                        }
                    }
                }
                let Some(s) = created else {
                    std::future::pending::<()>().await;
                    return;
                };
                s
            };

            info!(pipe = %full_pipe, "UI activation pipe listening");

            loop {
                match server.connect().await {
                    Ok(()) => {
                        let connected = server;
                        match ServerOptions::new()
                            .reject_remote_clients(true)
                            .create(&full_pipe)
                        {
                            Ok(next) => server = next,
                            Err(err) => {
                                warn!(error = %err, "failed to recreate UI activation pipe instance");
                                break;
                            }
                        }

                        let mut reader = BufReader::new(connected);
                        let mut line = String::new();
                        if let Ok(n) = tokio::time::timeout(
                            Duration::from_millis(500),
                            reader.read_line(&mut line),
                        )
                        .await
                        .unwrap_or(Ok(0))
                            && n > 0
                            && let Ok(cmd) = decode_line::<UiActivationCommand>(&line)
                        {
                            debug!(cmd = ?cmd, "received UI activation command");
                            let _ = output.send(cmd).await;
                        }
                    }
                    Err(err) => {
                        warn!(error = %err, "UI activation pipe accept failed");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }

            std::future::pending::<()>().await;
        }),
    )
}
