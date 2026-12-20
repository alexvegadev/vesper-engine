use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::sync::Mutex;
use vesper_protocol::{
    Request, RequestEnvelope, Response, ResponseEnvelope, decode_line, encode_line, pipe_path,
};

const ERROR_PIPE_BUSY: i32 = 231;

struct PersistentPipe {
    reader: BufReader<ReadHalf<NamedPipeClient>>,
    writer: WriteHalf<NamedPipeClient>,
    line_buf: String,
}

impl PersistentPipe {
    async fn connect(full_path: &str) -> Result<Self, String> {
        let mut attempts = 0;
        let client = loop {
            match ClientOptions::new().open(full_path) {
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
        let (read_half, write_half) = tokio::io::split(client);
        Ok(Self {
            reader: BufReader::new(read_half),
            writer: write_half,
            line_buf: String::with_capacity(1024),
        })
    }

    async fn roundtrip(&mut self, encoded: &str) -> Result<Response, String> {
        self.writer
            .write_all(encoded.as_bytes())
            .await
            .map_err(|e| format!("write error: {e}"))?;
        self.writer
            .flush()
            .await
            .map_err(|e| format!("flush error: {e}"))?;

        self.line_buf.clear();
        let bytes = tokio::time::timeout(
            Duration::from_secs(3),
            self.reader.read_line(&mut self.line_buf),
        )
        .await
        .map_err(|_| "daemon timed out".to_string())?
        .map_err(|e| format!("read error: {e}"))?;

        if bytes == 0 {
            return Err("daemon closed pipe".into());
        }

        let envelope: ResponseEnvelope =
            decode_line(&self.line_buf).map_err(|e| format!("decode error: {e}"))?;

        match envelope.response {
            Response::Error { code, message } => Err(format!("{code}: {message}")),
            other => Ok(other),
        }
    }
}

/// Persistent, auto-reconnecting Windows Named Pipe IPC client reused across UI status polls
/// and commands so every 3 s telemetry tick does not open/close a new pipe handle and `BufReader`.
#[derive(Clone)]
pub struct PersistentIpcClient {
    full_path: Arc<String>,
    conn: Arc<Mutex<Option<PersistentPipe>>>,
}

impl PersistentIpcClient {
    pub fn new(pipe_name: &str) -> Self {
        Self {
            full_path: Arc::new(pipe_path(pipe_name)),
            conn: Arc::new(Mutex::new(None)),
        }
    }

    pub async fn send_request(&self, request: Request) -> Result<Response, String> {
        let encoded = encode_line(&RequestEnvelope::new(request))
            .map_err(|e| format!("encode error: {e}"))?;

        let mut guard = self.conn.lock().await;

        // Try existing persistent pipe first; on broken pipe / EOF reconnect once seamlessly.
        if let Some(pipe) = guard.as_mut() {
            match pipe.roundtrip(&encoded).await {
                Ok(resp) => return Ok(resp),
                Err(_) => {
                    *guard = None;
                }
            }
        }

        let mut fresh = PersistentPipe::connect(&self.full_path).await?;
        let res = fresh.roundtrip(&encoded).await;
        if res.is_ok() {
            *guard = Some(fresh);
        }
        res
    }
}

/// Send one IPC request to `vesper-daemon` over a one-shot Windows Named Pipe connection.
#[allow(dead_code)]
pub async fn send_request(pipe_name: String, request: Request) -> Result<Response, String> {
    let encoded =
        encode_line(&RequestEnvelope::new(request)).map_err(|e| format!("encode error: {e}"))?;
    let mut pipe = PersistentPipe::connect(&pipe_path(&pipe_name)).await?;
    pipe.roundtrip(&encoded).await
}

/// Check whether a `vesper-daemon` Named Pipe is currently accepting connections.
pub fn is_daemon_running(pipe_name: &str) -> bool {
    let full = pipe_path(pipe_name);
    match std::fs::OpenOptions::new().read(true).write(true).open(&full) {
        Ok(_) => true,
        Err(err) => err.raw_os_error() == Some(ERROR_PIPE_BUSY),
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
