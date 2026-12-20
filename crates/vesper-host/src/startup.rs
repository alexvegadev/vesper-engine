//! Windows logon auto-start registration via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! with Windows Task Manager / Settings (`StartupApproved\Run`) inspection and legacy entry cleanup.

use std::fs;
use std::path::{Path, PathBuf};

use tracing::{info, warn};
use vesper_protocol::StartupStatus;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, KEY_WRITE, REG_BINARY, REG_EXPAND_SZ,
    REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::{PCWSTR, w};

use crate::HostError;

const RUN_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const STARTUP_APPROVED_SUBKEY: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");

/// Registry value name for the resident Vesper Engine background daemon.
const VAL_DAEMON: PCWSTR = w!("VesperEngineDaemon");

/// Legacy v0.1.2 NSIS value name for `vesper-ui.exe --tray`, cleaned up on write/disable.
const VAL_LEGACY_UI: PCWSTR = w!("VesperEngineUI");

/// 12-byte `StartupApproved` payload representing an enabled entry (`0x02` = approved/enabled).
const STARTUP_APPROVED_ENABLED: [u8; 12] = [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// Resolve the canonical path to `vesper-daemon.exe` alongside the currently running binary.
pub fn resolve_daemon_exe_path() -> Result<PathBuf, HostError> {
    let current = std::env::current_exe().map_err(|_| HostError::StartupUnavailable {
        reason: "could not determine current executable path".into(),
    })?;
    let candidate = if current
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("vesper-daemon.exe"))
    {
        current
    } else {
        current
            .parent()
            .map(|dir| dir.join("vesper-daemon.exe"))
            .ok_or_else(|| HostError::StartupUnavailable {
                reason: "could not determine executable directory".into(),
            })?
    };

    if !candidate.is_file() {
        return Err(HostError::StartupUnavailable {
            reason: format!(
                "vesper-daemon.exe not found at '{}'",
                candidate.display()
            ),
        });
    }

    Ok(strip_verbatim_prefix(&fs::canonicalize(&candidate).unwrap_or(candidate)))
}

/// Inspect the current user's Windows startup registration for Vesper Engine.
pub fn query_startup_status() -> StartupStatus {
    let registered_command = query_reg_string(RUN_SUBKEY, VAL_DAEMON);
    let configured = registered_command
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());

    let approved_bytes = query_reg_binary(STARTUP_APPROVED_SUBKEY, VAL_DAEMON);
    let disabled_by_windows = is_startup_approved_disabled(approved_bytes.as_deref());

    let matches_current_exe = match (
        registered_command.as_deref().and_then(extract_exe_from_command),
        resolve_daemon_exe_path().ok(),
    ) {
        (Some(registered), Some(current)) => paths_match_windows(&registered, &current),
        _ => false,
    };

    StartupStatus {
        enabled: configured && !disabled_by_windows,
        registered_command,
        matches_current_exe,
        disabled_by_windows,
    }
}

/// Enable or disable starting `vesper-daemon.exe` automatically on Windows user logon.
///
/// Always cleans up the legacy v0.1.2 `VesperEngineUI` entry and clears any Windows
/// Task Manager `StartupApproved` disable override when enabling.
pub fn set_startup_enabled(enabled: bool) -> Result<StartupStatus, HostError> {
    if enabled {
        let daemon_exe = resolve_daemon_exe_path()?;
        let cmd = format_startup_command(&daemon_exe);
        write_reg_string(RUN_SUBKEY, VAL_DAEMON, &cmd)?;

        // Clean up legacy v0.1.2 `vesper-ui.exe --tray` Run entry if present.
        let _ = delete_reg_value(RUN_SUBKEY, VAL_LEGACY_UI);
        let _ = delete_reg_value(STARTUP_APPROVED_SUBKEY, VAL_LEGACY_UI);

        // If Windows Task Manager previously disabled `VesperEngineDaemon`, mark it enabled again.
        if is_startup_approved_disabled(
            query_reg_binary(STARTUP_APPROVED_SUBKEY, VAL_DAEMON).as_deref(),
        ) && let Err(err) = write_reg_binary(
            STARTUP_APPROVED_SUBKEY,
            VAL_DAEMON,
            &STARTUP_APPROVED_ENABLED,
        ) {
            warn!(error = %err, "failed to clear StartupApproved disable flag");
        }

        info!(command = %cmd, "enabled Windows logon startup for vesper-daemon");
    } else {
        delete_reg_value(RUN_SUBKEY, VAL_DAEMON)?;
        let _ = delete_reg_value(RUN_SUBKEY, VAL_LEGACY_UI);
        let _ = delete_reg_value(STARTUP_APPROVED_SUBKEY, VAL_DAEMON);
        let _ = delete_reg_value(STARTUP_APPROVED_SUBKEY, VAL_LEGACY_UI);
        info!("disabled Windows logon startup for Vesper Engine");
    }

    Ok(query_startup_status())
}

/// Format an executable path as a quoted Windows `Run` registry command line.
pub(crate) fn format_startup_command(exe_path: &Path) -> String {
    let clean = strip_verbatim_prefix(exe_path);
    format!("\"{}\"", clean.display())
}

/// Extract the executable path from a Windows `Run` command line (quoted or unquoted).
pub(crate) fn extract_exe_from_command(cmd: &str) -> Option<PathBuf> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        let inner = rest[..end].trim();
        return (!inner.is_empty()).then(|| PathBuf::from(inner));
    }
    let first = trimmed.split_whitespace().next()?;
    (!first.is_empty()).then(|| PathBuf::from(first))
}

/// Decode a Windows `StartupApproved\Run` binary value.
///
/// Windows marks entries disabled when bit 0 of byte 0 is set (e.g. `0x03`, `0x07`)
/// and enabled when bit 0 is clear (e.g. `0x02`, `0x06`) or when the value is absent.
pub(crate) fn is_startup_approved_disabled(raw: Option<&[u8]>) -> bool {
    matches!(raw, Some([first, ..]) if (first & 0x01) == 1)
}

pub(crate) fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

pub(crate) fn paths_match_windows(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let resolved = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        resolved
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .trim_end_matches(['\\', '/'])
            .replace('/', "\\")
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

fn query_reg_string(subkey: PCWSTR, value_name: PCWSTR) -> Option<String> {
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_READ, &mut hkey) }.is_err() {
        return None;
    }

    let mut ty = REG_VALUE_TYPE::default();
    let mut byte_len = 0u32;
    let probe = unsafe {
        RegQueryValueExW(
            hkey,
            value_name,
            None,
            Some(&mut ty),
            None,
            Some(&mut byte_len),
        )
    };
    if probe.is_err() || byte_len == 0 || (ty != REG_SZ && ty != REG_EXPAND_SZ) {
        let _ = unsafe { RegCloseKey(hkey) };
        return None;
    }

    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    let read = unsafe {
        RegQueryValueExW(
            hkey,
            value_name,
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr().cast::<u8>()),
            Some(&mut byte_len),
        )
    };
    let _ = unsafe { RegCloseKey(hkey) };
    if read.is_err() {
        return None;
    }
    while buf.last() == Some(&0) {
        buf.pop();
    }
    Some(String::from_utf16_lossy(&buf))
}

fn query_reg_binary(subkey: PCWSTR, value_name: PCWSTR) -> Option<Vec<u8>> {
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_READ, &mut hkey) }.is_err() {
        return None;
    }

    let mut ty = REG_VALUE_TYPE::default();
    let mut byte_len = 0u32;
    let probe = unsafe {
        RegQueryValueExW(
            hkey,
            value_name,
            None,
            Some(&mut ty),
            None,
            Some(&mut byte_len),
        )
    };
    if probe.is_err() || byte_len == 0 || ty != REG_BINARY {
        let _ = unsafe { RegCloseKey(hkey) };
        return None;
    }

    let mut buf = vec![0u8; byte_len as usize];
    let read = unsafe {
        RegQueryValueExW(
            hkey,
            value_name,
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut byte_len),
        )
    };
    let _ = unsafe { RegCloseKey(hkey) };
    if read.is_err() {
        return None;
    }
    buf.truncate(byte_len as usize);
    Some(buf)
}

fn write_reg_string(subkey: PCWSTR, value_name: PCWSTR, value: &str) -> Result<(), HostError> {
    let mut hkey = HKEY::default();
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey,
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    }
    .ok()
    .map_err(|source| HostError::Win32 {
        context: "RegCreateKeyExW(Run)",
        source,
    })?;

    let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = unsafe {
        std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2)
    };
    let res = unsafe { RegSetValueExW(hkey, value_name, Some(0), REG_SZ, Some(bytes)) }
        .ok()
        .map_err(|source| HostError::Win32 {
            context: "RegSetValueExW(Run)",
            source,
        });
    let _ = unsafe { RegCloseKey(hkey) };
    res
}

fn write_reg_binary(subkey: PCWSTR, value_name: PCWSTR, data: &[u8]) -> Result<(), HostError> {
    let mut hkey = HKEY::default();
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey,
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    }
    .ok()
    .map_err(|source| HostError::Win32 {
        context: "RegCreateKeyExW(StartupApproved)",
        source,
    })?;

    let res = unsafe { RegSetValueExW(hkey, value_name, Some(0), REG_BINARY, Some(data)) }
        .ok()
        .map_err(|source| HostError::Win32 {
            context: "RegSetValueExW(StartupApproved)",
            source,
        });
    let _ = unsafe { RegCloseKey(hkey) };
    res
}

fn delete_reg_value(subkey: PCWSTR, value_name: PCWSTR) -> Result<(), HostError> {
    let mut hkey = HKEY::default();
    let open = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_SET_VALUE, &mut hkey) };
    if open == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    open.ok().map_err(|source| HostError::Win32 {
        context: "RegOpenKeyExW(delete)",
        source,
    })?;

    let del = unsafe { RegDeleteValueW(hkey, value_name) };
    let _ = unsafe { RegCloseKey(hkey) };
    if del == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    del.ok().map_err(|source| HostError::Win32 {
        context: "RegDeleteValueW",
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_extracts_quoted_and_unquoted_commands() {
        let verbatim = Path::new(r"\\?\C:\Users\Alice Smith\AppData\Local\Programs\VesperEngine\vesper-daemon.exe");
        let cmd = format_startup_command(verbatim);
        assert_eq!(
            cmd,
            r#""C:\Users\Alice Smith\AppData\Local\Programs\VesperEngine\vesper-daemon.exe""#
        );

        assert_eq!(
            extract_exe_from_command(&cmd),
            Some(PathBuf::from(
                r"C:\Users\Alice Smith\AppData\Local\Programs\VesperEngine\vesper-daemon.exe"
            ))
        );
        assert_eq!(
            extract_exe_from_command(r#""C:\Vesper\vesper-daemon.exe" --pipe custom"#),
            Some(PathBuf::from(r"C:\Vesper\vesper-daemon.exe"))
        );
        assert_eq!(
            extract_exe_from_command(r"C:\Vesper\vesper-daemon.exe --no-audio"),
            Some(PathBuf::from(r"C:\Vesper\vesper-daemon.exe"))
        );
        assert_eq!(extract_exe_from_command("   "), None);
    }

    #[test]
    fn decodes_windows_startup_approved_flags() {
        assert!(!is_startup_approved_disabled(None));
        assert!(!is_startup_approved_disabled(Some(&[])));
        assert!(!is_startup_approved_disabled(Some(&STARTUP_APPROVED_ENABLED)));
        assert!(!is_startup_approved_disabled(Some(&[0x06, 0, 0, 0])));
        assert!(is_startup_approved_disabled(Some(&[0x03, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8])));
        assert!(is_startup_approved_disabled(Some(&[0x07, 0, 0, 0])));
    }

    #[test]
    fn windows_path_comparison_ignores_case_slashes_and_verbatim_prefix() {
        assert!(paths_match_windows(
            Path::new(r"\\?\C:\Programs\VesperEngine\vesper-daemon.exe"),
            Path::new("c:/programs/vesperengine/vesper-daemon.exe"),
        ));
        assert!(!paths_match_windows(
            Path::new(r"C:\Downloads\vesper\vesper-daemon.exe"),
            Path::new(r"D:\Apps\vesper\vesper-daemon.exe"),
        ));
    }
}
