use std::process::Command;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::ClientOptions;
use vesper_protocol::{
    Request, RequestEnvelope, Response, ResponseEnvelope, decode_line, encode_line, pipe_path,
};

const ERROR_PIPE_BUSY: i32 = 231;

/// Send one IPC request to `vesper-daemon` over Windows Named Pipes and return its response.
pub async fn send_request(pipe_name: String, request: Request) -> Result<Response, String> {
    let full_path = pipe_path(&pipe_name);
    let mut attempts = 0;

    let client = loop {
        match ClientOptions::new().open(&full_path) {
            Ok(c) => break c,
            Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempts < 8 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
            Err(err) => {
                return Err(format!("daemon offline ({err})"));
            }
        }
    };

    let (read_half, mut write_half) = tokio::io::split(client);
    let encoded =
        encode_line(&RequestEnvelope::new(request)).map_err(|e| format!("encode error: {e}"))?;
    write_half
        .write_all(encoded.as_bytes())
        .await
        .map_err(|e| format!("write error: {e}"))?;
    write_half
        .flush()
        .await
        .map_err(|e| format!("flush error: {e}"))?;

    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    let bytes = tokio::time::timeout(Duration::from_secs(3), reader.read_line(&mut line))
        .await
        .map_err(|_| "daemon timed out".to_string())?
        .map_err(|e| format!("read error: {e}"))?;

    if bytes == 0 {
        return Err("daemon closed pipe".into());
    }

    let envelope: ResponseEnvelope =
        decode_line(&line).map_err(|e| format!("decode error: {e}"))?;

    match envelope.response {
        Response::Error { code, message } => Err(format!("{code}: {message}")),
        other => Ok(other),
    }
}

/// Spawn `vesper-daemon.exe` from the same directory as `vesper-ui.exe` (or via `PATH`).
pub fn spawn_daemon_process(pipe_name: &str) -> Result<(), String> {
    let daemon_exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("vesper-daemon.exe")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| std::path::PathBuf::from("vesper-daemon.exe"));

    let mut cmd = Command::new(&daemon_exe);
    cmd.arg("--pipe").arg(pipe_name);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn()
        .map_err(|e| format!("failed to launch '{}': {e}", daemon_exe.display()))?;

    Ok(())
}
