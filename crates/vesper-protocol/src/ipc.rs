use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::types::{
    BatteryPolicy, DaemonStatus, MonitorInfo, PauseReason, ShaderInfo, TargetMonitor, VideoFit,
};

/// Protocol schema version checked on every IPC exchange.
pub const PROTOCOL_VERSION: u32 = 1;

/// Default Named Pipe suffix under `\\.\pipe\`.
pub const DEFAULT_PIPE_NAME: &str = "vesper-engine-v1";

/// Build the full Windows Named Pipe path from a pipe name.
pub fn pipe_path(name: &str) -> String {
    if name.starts_with(r"\\.\pipe\") {
        name.to_string()
    } else {
        format!(r"\\.\pipe\{name}")
    }
}

/// Build the full Windows Named Pipe path used by `vesper-ui` for single-instance
/// activation and daemon-to-UI coordination (`OpenMain` / `ToggleHud` / `Quit`).
pub fn ui_activation_pipe_path(pipe_name: &str) -> String {
    let bare = pipe_name.strip_prefix(r"\\.\pipe\").unwrap_or(pipe_name);
    let sanitized: String = bare
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(r"\\.\pipe\vesper-engine-ui-{sanitized}")
}

/// Control commands sent to a running `vesper-ui` instance over its activation pipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiActivationCommand {
    OpenMain,
    ToggleHud,
    Quit,
}

/// Versioned request envelope sent from CLI/UI clients to the daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestEnvelope {
    pub version: u32,
    pub request: Request,
}

impl RequestEnvelope {
    pub fn new(request: Request) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            request,
        }
    }
}

/// Commands supported by `vesper-daemon` over Named Pipes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Status,
    ListMonitors,
    ListShaders,
    ApplyShader {
        shader_id: String,
        #[serde(default)]
        target: TargetMonitor,
    },
    ApplyVideo {
        path: String,
        #[serde(default)]
        target: TargetMonitor,
        #[serde(default)]
        fit: VideoFit,
        #[serde(default = "default_muted")]
        muted: bool,
    },
    ApplyWeb {
        url: String,
        #[serde(default)]
        target: TargetMonitor,
        #[serde(default = "default_muted")]
        muted: bool,
    },
    ApplyImage {
        path: String,
        #[serde(default)]
        target: TargetMonitor,
        #[serde(default)]
        fit: VideoFit,
    },
    ApplyPackage {
        package_dir: String,
        #[serde(default)]
        target: TargetMonitor,
    },
    Next {
        #[serde(default)]
        target: TargetMonitor,
    },
    Pause {
        #[serde(default = "default_manual_reason")]
        reason: PauseReason,
    },
    Resume {
        #[serde(default = "default_manual_reason")]
        reason: PauseReason,
    },
    SetFps {
        fps: u32,
    },
    SetVolume {
        volume: f32,
    },
    SetMuted {
        muted: bool,
    },
    SetWatcherPolicy {
        pause_on_fullscreen: Option<bool>,
        pause_on_quns_busy: Option<bool>,
        pause_on_session_lock: Option<bool>,
        battery_policy: Option<BatteryPolicy>,
    },
    SetAudioPolicy {
        loopback_enabled: Option<bool>,
        auto_mute_on_external_audio: Option<bool>,
    },
    SetAutoTheme {
        enabled: bool,
    },
    SetStartup {
        enabled: bool,
    },
    Shutdown,
}

fn default_manual_reason() -> PauseReason {
    PauseReason::Manual
}

fn default_muted() -> bool {
    true
}

/// Versioned response envelope returned by `vesper-daemon`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResponseEnvelope {
    pub version: u32,
    pub response: Response,
}

impl ResponseEnvelope {
    pub fn ok(response: Response) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            response,
        }
    }

    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            response: Response::Error {
                code: code.into(),
                message: message.into(),
            },
        }
    }
}

/// Response payloads returned by `vesper-daemon`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Response {
    Status(DaemonStatus),
    Monitors { monitors: Vec<MonitorInfo> },
    Shaders { shaders: Vec<ShaderInfo> },
    Ack { message: String },
    Error { code: String, message: String },
}

#[derive(Debug, Error)]
pub enum CodecError {
    #[error("failed to serialize IPC message: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("IPC frame exceeded maximum allowed size ({size} > {max} bytes)")]
    FrameTooLarge { size: usize, max: usize },
}

/// Maximum size for a single NDJSON IPC frame (256 KiB).
pub const MAX_FRAME_BYTES: usize = 256 * 1024;

/// Encode a message as a single newline-delimited JSON line.
pub fn encode_line<T: Serialize>(value: &T) -> Result<String, CodecError> {
    let mut json = serde_json::to_string(value)?;
    if json.len() > MAX_FRAME_BYTES {
        return Err(CodecError::FrameTooLarge {
            size: json.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    json.push('\n');
    Ok(json)
}

/// Decode a single newline-delimited JSON line.
pub fn decode_line<T: for<'de> Deserialize<'de>>(line: &str) -> Result<T, CodecError> {
    if line.len() > MAX_FRAME_BYTES {
        return Err(CodecError::FrameTooLarge {
            size: line.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    Ok(serde_json::from_str(line.trim())?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::MonitorId;

    #[test]
    fn roundtrip_request_envelope() {
        let req = RequestEnvelope::new(Request::ApplyShader {
            shader_id: "vesper-aurora".into(),
            target: TargetMonitor::Id(MonitorId::new(r"\\.\DISPLAY1")),
        });
        let encoded = encode_line(&req).expect("encode request");
        assert!(encoded.ends_with('\n'));
        let decoded: RequestEnvelope = decode_line(&encoded).expect("decode request");
        assert_eq!(req, decoded);
    }

    #[test]
    fn roundtrip_apply_video_and_watcher_policy() {
        let req = RequestEnvelope::new(Request::ApplyVideo {
            path: r"C:\Wallpapers\loop.mp4".into(),
            target: TargetMonitor::Primary,
            fit: VideoFit::Cover,
            muted: true,
        });
        let encoded = encode_line(&req).expect("encode video request");
        let decoded: RequestEnvelope = decode_line(&encoded).expect("decode video request");
        assert_eq!(req, decoded);

        let policy_req = RequestEnvelope::new(Request::SetWatcherPolicy {
            pause_on_fullscreen: Some(true),
            pause_on_quns_busy: Some(false),
            pause_on_session_lock: Some(true),
            battery_policy: Some(BatteryPolicy::ThrottleFps(24)),
        });
        let encoded = encode_line(&policy_req).expect("encode policy request");
        let decoded: RequestEnvelope = decode_line(&encoded).expect("decode policy request");
        assert_eq!(policy_req, decoded);
    }

    #[test]
    fn roundtrip_response_envelope() {
        let resp = ResponseEnvelope::ok(Response::Ack {
            message: "paused".into(),
        });
        let encoded = encode_line(&resp).expect("encode response");
        let decoded: ResponseEnvelope = decode_line(&encoded).expect("decode response");
        assert_eq!(resp, decoded);
    }

    #[test]
    fn pipe_path_normalizes_prefix() {
        assert_eq!(pipe_path("vesper-engine-v1"), r"\\.\pipe\vesper-engine-v1");
        assert_eq!(
            pipe_path(r"\\.\pipe\custom-pipe"),
            r"\\.\pipe\custom-pipe"
        );
    }

    #[test]
    fn ui_activation_pipe_and_startup_request_roundtrip() {
        assert_eq!(
            ui_activation_pipe_path("vesper-engine-v1"),
            r"\\.\pipe\vesper-engine-ui-vesper-engine-v1"
        );
        assert_eq!(
            ui_activation_pipe_path(r"\\.\pipe\test pipe/1"),
            r"\\.\pipe\vesper-engine-ui-test_pipe_1"
        );

        let req = RequestEnvelope::new(Request::SetStartup { enabled: true });
        let encoded = encode_line(&req).expect("encode SetStartup");
        let decoded: RequestEnvelope = decode_line(&encoded).expect("decode SetStartup");
        assert_eq!(req, decoded);

        for cmd in [
            UiActivationCommand::OpenMain,
            UiActivationCommand::ToggleHud,
            UiActivationCommand::Quit,
        ] {
            let line = encode_line(&cmd).expect("encode activation cmd");
            let back: UiActivationCommand = decode_line(&line).expect("decode activation cmd");
            assert_eq!(cmd, back);
        }
    }
}
