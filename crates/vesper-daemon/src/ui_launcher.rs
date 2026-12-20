//! On-demand `vesper-ui.exe` activation and process spawning from `vesper-daemon`.
//!
//! When the user clicks the daemon's tray icon or presses `Ctrl+Alt+Space`, the daemon first
//! tries signaling an already-running `vesper-ui` instance over its local activation Named Pipe
//! (`\\.\pipe\vesper-engine-ui-<pipe>`). Only if `vesper-ui` is not running does it spawn a new
//! `vesper-ui.exe` process.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use tracing::{debug, info, warn};
use vesper_protocol::{UiActivationCommand, encode_line, ui_activation_pipe_path};

const ERROR_PIPE_BUSY: i32 = 231;

/// Attempt to deliver an activation command to a running `vesper-ui` instance.
///
/// Returns `true` if a running `vesper-ui` received the command, `false` if none is running.
pub fn try_send_ui_activation(pipe_name: &str, cmd: UiActivationCommand) -> bool {
    let pipe = ui_activation_pipe_path(pipe_name);
    let Ok(payload) = encode_line(&cmd) else {
        return false;
    };

    for attempt in 0..4 {
        match OpenOptions::new().read(true).write(true).open(&pipe) {
            Ok(mut file) => {
                if file.write_all(payload.as_bytes()).is_ok() && file.flush().is_ok() {
                    debug!(pipe = %pipe, cmd = ?cmd, "signaled running vesper-ui instance");
                    return true;
                }
                return false;
            }
            Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempt < 3 => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return false,
        }
    }
    false
}

/// Dispatch `OpenMain` or `ToggleHud` off the daemon's render thread:
/// signals an existing `vesper-ui` if present, otherwise spawns `vesper-ui.exe`.
pub fn dispatch_ui_command_async(pipe_name: &str, cmd: UiActivationCommand) {
    let pipe = pipe_name.to_string();
    let _ = std::thread::Builder::new()
        .name("vesper-ui-launch".into())
        .spawn(move || {
            if try_send_ui_activation(&pipe, cmd) {
                return;
            }
            match cmd {
                UiActivationCommand::OpenMain => spawn_ui_process(&pipe, false),
                UiActivationCommand::ToggleHud => spawn_ui_process(&pipe, true),
                UiActivationCommand::Quit => {}
            }
        });
}

/// Synchronously ask any open `vesper-ui` window to exit during a full "Quit Vesper Engine".
pub fn notify_ui_quit_sync(pipe_name: &str) {
    let _ = try_send_ui_activation(pipe_name, UiActivationCommand::Quit);
}

fn spawn_ui_process(pipe_name: &str, hud: bool) {
    let ui_exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("vesper-ui.exe")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("vesper-ui.exe"));

    let mut cmd = Command::new(&ui_exe);
    cmd.arg("--pipe").arg(pipe_name);
    if hud {
        cmd.arg("--hud");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    match cmd.spawn() {
        Ok(_) => info!(exe = %ui_exe.display(), hud, "spawned vesper-ui on demand"),
        Err(err) => warn!(exe = %ui_exe.display(), error = %err, "failed to launch vesper-ui"),
    }
}
