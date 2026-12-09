use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use self_update::update::{AsyncReleaseUpdate, Release, ReleaseAsset};
use self_update::{ArchiveKind, Download, Extract, MoveAll};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::CatalogError;

/// Default GitHub repository (`owner/repo`) queried for official releases.
pub const DEFAULT_GITHUB_REPO: &str = "alexvegadev/vesper-engine";

/// Maximum update installer/archive payload size (200 MiB).
pub const MAX_UPDATE_BYTES: u64 = 200 * 1024 * 1024;

/// Maximum `SHA256SUMS.txt` metadata file size (1 MiB).
const MAX_CHECKSUMS_BYTES: u64 = 1024 * 1024;

/// Coordinated Windows executables shipped in portable Vesper Engine releases.
pub const VESPER_SUITE_BINARIES: &[&str] = &[
    "vesper-daemon.exe",
    "vesper-ui.exe",
    "vesper-cli.exe",
];

/// Detected Windows installation method for the currently running Vesper binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallMode {
    /// Installed via the WiX v4 per-user MSI installer.
    Msi,
    /// Installed via the NSIS setup installer.
    Nsis,
    /// Running from a portable `.zip` extraction (or dev directory).
    Portable,
}

impl fmt::Display for InstallMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InstallMode::Msi => write!(f, "MSI"),
            InstallMode::Nsis => write!(f, "NSIS"),
            InstallMode::Portable => write!(f, "Portable"),
        }
    }
}

/// Result of checking GitHub Releases via `self_update` against the running SemVer version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub install_mode: InstallMode,
    pub release_url: String,
    pub release_notes: String,
    pub asset_name: Option<String>,
    pub asset_download_url: Option<String>,
    /// Optional `sha256:<hex>` digest returned directly by GitHub's Releases API.
    pub asset_digest: Option<String>,
    pub checksums_url: Option<String>,
}

/// Staged, SHA-256-verified update installer or portable `.zip` archive ready to apply.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifiedUpdate {
    pub version: String,
    pub install_mode: InstallMode,
    pub file_path: PathBuf,
    pub sha256: String,
    pub verified_against_checksums: bool,
}

/// Outcome of applying a [`VerifiedUpdate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UpdateApplyOutcome {
    /// Launched the verified Windows installer (`.msi` or NSIS `-setup.exe`).
    /// Callers running inside the install directory should exit so files aren't locked.
    InstallerLaunched {
        version: String,
        installer_path: PathBuf,
        mode: InstallMode,
    },
    /// Replaced portable suite binaries in-place via `self_update::Extract`, `MoveAll`,
    /// and `self_replace::self_replace`.
    PortableReplaced {
        version: String,
        replaced_binaries: Vec<String>,
    },
}

/// Default per-user staging directory for downloaded update artifacts.
pub fn default_update_staging_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("vesper-engine")
        .join("updates")
}

/// Detect whether the currently running Vesper binary was installed via MSI, NSIS, or Portable ZIP.
pub fn detect_install_mode() -> InstallMode {
    let Ok(exe) = std::env::current_exe() else {
        return InstallMode::Portable;
    };
    let Some(exe_dir) = exe.parent() else {
        return InstallMode::Portable;
    };

    let has_uninstall_exe = exe_dir.join("uninstall.exe").exists();
    let default_msi_dir = dirs::data_local_dir().map(|d| d.join("Programs").join("VesperEngine"));
    let (nsis_install_loc, msi_installed) = query_windows_install_registry();

    detect_install_mode_from(
        exe_dir,
        has_uninstall_exe,
        nsis_install_loc.as_deref(),
        msi_installed,
        default_msi_dir.as_deref(),
    )
}

fn detect_install_mode_from(
    exe_dir: &Path,
    has_uninstall_exe: bool,
    nsis_install_loc: Option<&Path>,
    msi_installed: bool,
    default_msi_dir: Option<&Path>,
) -> InstallMode {
    if has_uninstall_exe {
        return InstallMode::Nsis;
    }
    if let Some(loc) = nsis_install_loc
        && paths_match_windows(exe_dir, loc)
    {
        return InstallMode::Nsis;
    }
    if msi_installed
        && let Some(msi_dir) = default_msi_dir
        && paths_match_windows(exe_dir, msi_dir)
    {
        return InstallMode::Msi;
    }
    InstallMode::Portable
}

fn paths_match_windows(a: &Path, b: &Path) -> bool {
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

#[cfg(windows)]
fn query_windows_install_registry() -> (Option<PathBuf>, bool) {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::core::{PCWSTR, w};

    fn query_string(subkey: PCWSTR, value_name: PCWSTR) -> Option<String> {
        let mut hkey = HKEY::default();
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_READ, &mut hkey) }
            .is_err()
        {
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

    fn query_dword(subkey: PCWSTR, value_name: PCWSTR) -> Option<u32> {
        let mut hkey = HKEY::default();
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_READ, &mut hkey) }
            .is_err()
        {
            return None;
        }
        let mut val = 0u32;
        let mut ty = REG_VALUE_TYPE::default();
        let mut len = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                value_name,
                None,
                Some(&mut ty),
                Some((&mut val as *mut u32).cast::<u8>()),
                Some(&mut len),
            )
        };
        let _ = unsafe { RegCloseKey(hkey) };
        if status.is_ok() && ty == REG_DWORD {
            Some(val)
        } else {
            None
        }
    }

    let nsis_loc = query_string(
        w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\VesperEngine"),
        w!("InstallLocation"),
    )
    .filter(|s| !s.trim().is_empty())
    .map(PathBuf::from);

    let msi_installed = query_dword(w!(r"Software\VesperEngine"), w!("installed")) == Some(1);

    (nsis_loc, msi_installed)
}

#[cfg(not(windows))]
fn query_windows_install_registry() -> (Option<PathBuf>, bool) {
    (None, false)
}

/// High-level GitHub Releases self-updater powered by the `self_update` crate.
#[derive(Clone, Default)]
pub struct UpdateClient;

impl UpdateClient {
    pub fn new() -> Result<Self, CatalogError> {
        Ok(Self)
    }

    /// Check GitHub Releases (`releases/latest`) for a newer SemVer release using
    /// `self_update::backends::github::Update`, selecting the matching asset for the
    /// auto-detected [`InstallMode`].
    pub async fn check_latest(
        &self,
        current_version: &str,
        repo: &str,
    ) -> Result<UpdateCheckResult, CatalogError> {
        self.check_latest_for_mode(current_version, repo, detect_install_mode())
            .await
    }

    /// Check GitHub Releases (`releases/latest`) for a specific [`InstallMode`].
    pub async fn check_latest_for_mode(
        &self,
        current_version: &str,
        repo: &str,
        install_mode: InstallMode,
    ) -> Result<UpdateCheckResult, CatalogError> {
        let (owner, name) = parse_repo(repo)?;
        let cur_clean = current_version.trim().trim_start_matches('v');

        let updater = self_update::backends::github::Update::configure()
            .repo_owner(owner)
            .repo_name(name)
            .bin_name("vesper-ui")
            .current_version(cur_clean)
            .auth_token_from_env()
            .no_confirm(true)
            .show_output(false)
            .show_download_progress(false)
            .build()
            .map_err(|e| CatalogError::Update(e.to_string()))?;

        let releases = updater
            .get_latest_release_async()
            .await
            .map_err(|e| CatalogError::Update(e.to_string()))?;

        let latest = releases
            .latest()
            .ok_or_else(|| CatalogError::Update("no GitHub releases found".into()))?;

        evaluate_release(cur_clean, latest, install_mode)
    }

    /// Download the selected release asset via `self_update::Download` to `staging_dir`
    /// and verify its SHA-256 checksum against both `SHA256SUMS.txt` and GitHub's
    /// per-asset digest when present.
    pub async fn download_and_verify(
        &self,
        check: &UpdateCheckResult,
        staging_dir: &Path,
    ) -> Result<VerifiedUpdate, CatalogError> {
        let download_url = check.asset_download_url.as_deref().ok_or_else(|| {
            CatalogError::Update(format!(
                "release v{} has no Windows x64 asset for {} mode",
                check.latest_version, check.install_mode
            ))
        })?;
        let asset_name = check
            .asset_name
            .as_deref()
            .unwrap_or("vesper-engine-setup.exe");

        if !download_url.starts_with("https://") {
            return Err(CatalogError::DownloadRejected(
                "refusing non-HTTPS update URL".into(),
            ));
        }

        // 1. Fetch optional SHA256SUMS.txt before downloading the release payload.
        let sums_expected_sha256 = if let Some(sums_url) = &check.checksums_url {
            if !sums_url.starts_with("https://") {
                return Err(CatalogError::DownloadRejected(
                    "refusing non-HTTPS checksums URL".into(),
                ));
            }
            let mut buf = Vec::new();
            let mut dl = Download::from_url(sums_url);
            dl.request_header(self_update::http::header::ACCEPT, "application/octet-stream")
                .max_download_size(MAX_CHECKSUMS_BYTES)
                .timeout(Duration::from_secs(30));
            apply_github_env_auth(&mut dl, sums_url);
            dl.download_to_async(&mut buf)
                .await
                .map_err(|e| CatalogError::Update(format!("failed to fetch SHA256SUMS.txt: {e}")))?;
            let text = String::from_utf8_lossy(&buf);
            parse_sha256_sums(&text, asset_name)
        } else {
            None
        };

        let api_expected_sha256 = check
            .asset_digest
            .as_deref()
            .and_then(parse_github_sha256_digest);

        fs::create_dir_all(staging_dir)?;
        let safe_name = Path::new(asset_name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("vesper-update.bin");
        let part_path = staging_dir.join(format!("{safe_name}.part"));
        let final_path = staging_dir.join(safe_name);

        let file = File::create(&part_path)?;
        let mut hashing = HashingWriter::new(file);

        let mut dl = Download::from_url(download_url);
        dl.request_header(self_update::http::header::ACCEPT, "application/octet-stream")
            .max_download_size(MAX_UPDATE_BYTES)
            .timeout(Duration::from_secs(120));
        apply_github_env_auth(&mut dl, download_url);

        if let Err(err) = dl.download_to_async(&mut hashing).await {
            drop(hashing);
            let _ = fs::remove_file(&part_path);
            return Err(CatalogError::Update(format!("download failed: {err}")));
        }

        let (mut file, actual_sha256) = hashing.finish();
        file.flush()?;
        drop(file);

        // Verify against every available SHA-256 source (both must pass if both exist).
        let mut verified = false;
        for expected in [sums_expected_sha256, api_expected_sha256]
            .into_iter()
            .flatten()
        {
            if !actual_sha256.eq_ignore_ascii_case(&expected) {
                let _ = fs::remove_file(&part_path);
                return Err(CatalogError::ChecksumMismatch {
                    expected,
                    actual: actual_sha256,
                });
            }
            verified = true;
        }

        if final_path.exists() {
            let _ = fs::remove_file(&final_path);
        }
        fs::rename(&part_path, &final_path)?;

        Ok(VerifiedUpdate {
            version: check.latest_version.clone(),
            install_mode: check.install_mode,
            file_path: final_path,
            sha256: actual_sha256,
            verified_against_checksums: verified,
        })
    }
}

/// Apply a downloaded, verified update according to the artifact type:
/// - `.msi` → launches `msiexec /i <msi>`
/// - `.exe` → launches the NSIS installer directly
/// - `.zip` → extracts via `self_update::Extract`, transactionally replaces sibling suite
///   binaries via `self_update::MoveAll`, and replaces the running executable via
///   `self_replace::self_replace`.
pub fn apply_verified_update(verified: &VerifiedUpdate) -> Result<UpdateApplyOutcome, CatalogError> {
    let lower_name = verified
        .file_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if lower_name.ends_with(".msi") {
        Command::new("msiexec")
            .arg("/i")
            .arg(&verified.file_path)
            .spawn()
            .map_err(|e| CatalogError::Update(format!("failed to launch msiexec: {e}")))?;

        return Ok(UpdateApplyOutcome::InstallerLaunched {
            version: verified.version.clone(),
            installer_path: verified.file_path.clone(),
            mode: InstallMode::Msi,
        });
    }

    if lower_name.ends_with(".exe") {
        Command::new(&verified.file_path)
            .spawn()
            .map_err(|e| {
                CatalogError::Update(format!(
                    "failed to launch installer '{}': {e}",
                    verified.file_path.display()
                ))
            })?;

        return Ok(UpdateApplyOutcome::InstallerLaunched {
            version: verified.version.clone(),
            installer_path: verified.file_path.clone(),
            mode: InstallMode::Nsis,
        });
    }

    if lower_name.ends_with(".zip") {
        let current_exe = std::env::current_exe()?;
        let install_dir = current_exe.parent().ok_or_else(|| {
            CatalogError::Update("could not determine executable directory".into())
        })?;
        let replaced = apply_portable_zip_to_dir(&verified.file_path, install_dir, &current_exe)?;
        let _ = fs::remove_file(&verified.file_path);
        return Ok(UpdateApplyOutcome::PortableReplaced {
            version: verified.version.clone(),
            replaced_binaries: replaced,
        });
    }

    Err(CatalogError::Update(format!(
        "unsupported update package format: '{}'",
        verified.file_path.display()
    )))
}

/// Restart the current executable after a successful in-place portable update using
/// `self_update::restart::restart()`.
pub fn restart_current_process() -> Result<(), CatalogError> {
    match self_update::restart::restart() {
        Ok(infallible) => match infallible {},
        Err(err) => Err(CatalogError::Update(format!(
            "failed to relaunch updated binary: {err}"
        ))),
    }
}

fn apply_portable_zip_to_dir(
    zip_path: &Path,
    install_dir: &Path,
    current_exe: &Path,
) -> Result<Vec<String>, CatalogError> {
    // Stage and stash inside `install_dir` so MoveAll's atomic `fs::rename` stays on one volume.
    let staging = tempfile::Builder::new()
        .prefix(".vesper-update-stage-")
        .tempdir_in(install_dir)
        .map_err(|e| {
            CatalogError::Update(format!(
                "install directory '{}' is not writable for portable update: {e}",
                install_dir.display()
            ))
        })?;
    let stash = tempfile::Builder::new()
        .prefix(".vesper-update-stash-")
        .tempdir_in(install_dir)?;

    Extract::from_source(zip_path)
        .archive(ArchiveKind::Zip)
        .extract_into(staging.path())
        .map_err(|e| CatalogError::Archive(format!("failed to extract update zip: {e}")))?;

    let extracted_bins = locate_suite_binaries(staging.path());
    if extracted_bins.is_empty() {
        return Err(CatalogError::Archive(
            "update zip did not contain any Vesper Engine executables".into(),
        ));
    }

    let current_name = current_exe
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let mut self_staged: Option<(String, PathBuf)> = None;
    let mut sibling_moves: Vec<(String, PathBuf, PathBuf)> = Vec::new();

    for (bin_name, staged_path) in extracted_bins {
        if bin_name.eq_ignore_ascii_case(&current_name) {
            self_staged = Some((bin_name, staged_path));
        } else {
            sibling_moves.push((bin_name.clone(), staged_path, install_dir.join(&bin_name)));
        }
    }

    let mut replaced = Vec::new();

    // 1. Replace sibling binaries transactionally first (with brief retry while daemon exits).
    if !sibling_moves.is_empty() {
        commit_sibling_moves_with_retry(&sibling_moves, stash.path())?;
        for (name, _, _) in &sibling_moves {
            replaced.push(name.clone());
        }
    }

    // 2. Replace the currently running executable safely on Windows using `self-replace`.
    if let Some((name, staged_self)) = self_staged {
        self_replace::self_replace(&staged_self).map_err(|e| {
            CatalogError::Update(format!(
                "failed to replace running executable '{name}': {e}"
            ))
        })?;
        replaced.push(name);
    }

    replaced.sort();
    Ok(replaced)
}

fn commit_sibling_moves_with_retry(
    moves: &[(String, PathBuf, PathBuf)],
    stash_root: &Path,
) -> Result<(), CatalogError> {
    const MAX_ATTEMPTS: usize = 10;
    let mut last_err = None;

    for attempt in 0..MAX_ATTEMPTS {
        let attempt_stash = stash_root.join(format!("attempt-{attempt}"));
        fs::create_dir_all(&attempt_stash)?;

        let mut tx = MoveAll::from_temp(&attempt_stash);
        for (_, src, dst) in moves {
            tx.add(src, dst);
        }

        match tx.commit() {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = Some(err.to_string());
                if attempt + 1 < MAX_ATTEMPTS {
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        }
    }

    Err(CatalogError::Update(format!(
        "failed to replace Vesper binaries (make sure other Vesper processes are closed): {}",
        last_err.unwrap_or_else(|| "unknown error".into())
    )))
}

fn locate_suite_binaries(extracted_root: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let search_dir = resolve_binary_root(extracted_root);

    for &bin in VESPER_SUITE_BINARIES {
        let candidate = search_dir.join(bin);
        if candidate.is_file() {
            found.push((bin.to_string(), candidate));
        }
    }
    found
}

fn resolve_binary_root(extracted_root: &Path) -> PathBuf {
    if VESPER_SUITE_BINARIES
        .iter()
        .any(|bin| extracted_root.join(bin).is_file())
    {
        return extracted_root.to_path_buf();
    }

    // Support archives wrapped in a single top-level directory (e.g. `vesper-engine-0.1.1-windows-x64/`).
    if let Ok(entries) = fs::read_dir(extracted_root) {
        let dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        if dirs.len() == 1 {
            return dirs[0].clone();
        }
    }

    extracted_root.to_path_buf()
}

fn parse_repo(repo: &str) -> Result<(&str, &str), CatalogError> {
    let trimmed = repo.trim().trim_matches('/');
    let (owner, name) = trimmed.split_once('/').ok_or_else(|| {
        CatalogError::Update(format!(
            "invalid GitHub repository '{repo}': expected 'owner/repo'"
        ))
    })?;
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return Err(CatalogError::Update(format!(
            "invalid GitHub repository '{repo}': expected 'owner/repo'"
        )));
    }
    Ok((owner, name))
}

fn apply_github_env_auth(dl: &mut Download, url: &str) {
    if !url.starts_with("https://api.github.com/") {
        return;
    }
    let token = std::env::var("GH_TOKEN")
        .ok()
        .or_else(|| std::env::var("GITHUB_TOKEN").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(tok) = token {
        dl.request_header(
            self_update::http::header::AUTHORIZATION,
            format!("token {tok}"),
        );
    }
}

fn evaluate_release(
    current_version: &str,
    release: &Release,
    install_mode: InstallMode,
) -> Result<UpdateCheckResult, CatalogError> {
    let cur_str = current_version.trim().trim_start_matches('v');
    let lat_str = release.version().trim().trim_start_matches('v');

    let cur = Version::parse(cur_str)
        .map_err(|e| CatalogError::Update(format!("invalid current version '{cur_str}': {e}")))?;
    let lat = Version::parse(lat_str)
        .map_err(|e| CatalogError::Update(format!("invalid release version '{lat_str}': {e}")))?;

    let update_available = self_update::version::bump_is_greater(cur_str, lat_str)
        .unwrap_or_else(|_| lat > cur);

    let asset = select_windows_asset(release.assets(), install_mode);
    let checksums_url = release
        .assets()
        .iter()
        .find(|a| {
            let n = a.name();
            n.eq_ignore_ascii_case("SHA256SUMS.txt") || n.ends_with(".sha256")
        })
        .map(|a| a.download_url().to_string());

    Ok(UpdateCheckResult {
        current_version: cur.to_string(),
        latest_version: lat.to_string(),
        update_available,
        install_mode,
        release_url: release.release_notes_url().unwrap_or_default().to_string(),
        release_notes: release.body().unwrap_or_default().to_string(),
        asset_name: asset.map(|a| a.name().to_string()),
        asset_download_url: asset.map(|a| a.download_url().to_string()),
        asset_digest: asset.and_then(|a| a.digest().map(ToString::to_string)),
        checksums_url,
    })
}

fn select_windows_asset(assets: &[ReleaseAsset], mode: InstallMode) -> Option<&ReleaseAsset> {
    let suffixes: &[&str] = match mode {
        InstallMode::Msi => &[".msi", "-setup.exe", ".exe", "windows-x64.zip", ".zip"],
        InstallMode::Nsis => &["-setup.exe", ".msi", ".exe", "windows-x64.zip", ".zip"],
        InstallMode::Portable => &["windows-x64.zip", ".zip", ".msi", "-setup.exe", ".exe"],
    };

    for suffix in suffixes {
        if let Some(a) = assets
            .iter()
            .find(|a| a.name().to_ascii_lowercase().ends_with(suffix))
        {
            return Some(a);
        }
    }
    None
}

/// Parse a GNU `sha256sum`-format `SHA256SUMS.txt` file for a specific filename.
pub fn parse_sha256_sums(content: &str, target_filename: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if hash.len() == 64 && name.eq_ignore_ascii_case(target_filename) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Parse a GitHub API per-asset digest of the form `"sha256:<64 hex chars>"`.
pub fn parse_github_sha256_digest(digest: &str) -> Option<String> {
    let hex_part = digest.trim().strip_prefix("sha256:")?;
    if hex_part.len() == 64 && hex_part.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(hex_part.to_ascii_lowercase())
    } else {
        None
    }
}

struct HashingWriter<W> {
    inner: W,
    hasher: Sha256,
}

impl<W> HashingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
        }
    }

    fn finish(self) -> (W, String) {
        (self.inner, hex::encode(self.hasher.finalize()))
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    fn sample_release() -> Release {
        let mut builder = Release::builder();
        builder
            .name("Vesper Engine v0.2.0")
            .version("0.2.0")
            .date("2026-12-06T00:00:00Z")
            .body("Release notes")
            .release_notes_url("https://github.com/alexvegadev/vesper-engine/releases/tag/v0.2.0")
            .assets(vec![
                ReleaseAsset::new(
                    "vesper-engine-0.2.0-windows-x64.zip",
                    "https://api.github.com/repos/alexvegadev/vesper-engine/releases/assets/1",
                )
                .with_digest(
                    "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                ),
                ReleaseAsset::new(
                    "vesper-engine-0.2.0-setup.exe",
                    "https://api.github.com/repos/alexvegadev/vesper-engine/releases/assets/2",
                ),
                ReleaseAsset::new(
                    "vesper-engine-0.2.0-x64.msi",
                    "https://api.github.com/repos/alexvegadev/vesper-engine/releases/assets/3",
                ),
                ReleaseAsset::new(
                    "SHA256SUMS.txt",
                    "https://api.github.com/repos/alexvegadev/vesper-engine/releases/assets/4",
                ),
            ]);
        builder.build().unwrap()
    }

    #[test]
    fn evaluates_semver_update_and_selects_asset_per_install_mode() {
        let release = sample_release();

        let msi = evaluate_release("0.1.0", &release, InstallMode::Msi).unwrap();
        assert!(msi.update_available);
        assert_eq!(msi.latest_version, "0.2.0");
        assert_eq!(msi.asset_name.as_deref(), Some("vesper-engine-0.2.0-x64.msi"));
        assert!(msi.checksums_url.is_some());

        let nsis = evaluate_release("0.1.0", &release, InstallMode::Nsis).unwrap();
        assert_eq!(
            nsis.asset_name.as_deref(),
            Some("vesper-engine-0.2.0-setup.exe")
        );

        let portable = evaluate_release("0.1.0", &release, InstallMode::Portable).unwrap();
        assert_eq!(
            portable.asset_name.as_deref(),
            Some("vesper-engine-0.2.0-windows-x64.zip")
        );
        assert_eq!(
            portable.asset_digest.as_deref(),
            Some("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );

        let same = evaluate_release("0.2.0", &release, InstallMode::Portable).unwrap();
        assert!(!same.update_available);
    }

    #[test]
    fn detects_install_mode_from_filesystem_and_registry_signals() {
        let msi_dir = Path::new(r"C:\Users\Test\AppData\Local\Programs\VesperEngine");
        let portable_dir = Path::new(r"D:\Tools\vesper-engine");

        assert_eq!(
            detect_install_mode_from(msi_dir, true, None, true, Some(msi_dir)),
            InstallMode::Nsis
        );
        assert_eq!(
            detect_install_mode_from(msi_dir, false, Some(msi_dir), false, Some(msi_dir)),
            InstallMode::Nsis
        );
        assert_eq!(
            detect_install_mode_from(msi_dir, false, None, true, Some(msi_dir)),
            InstallMode::Msi
        );
        assert_eq!(
            detect_install_mode_from(portable_dir, false, Some(msi_dir), true, Some(msi_dir)),
            InstallMode::Portable
        );
    }

    #[test]
    fn parses_sha256sums_and_github_digests() {
        let sums = "\
# Vesper release checksums
0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  vesper-engine-0.2.0-x64.msi
fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210 *vesper-engine-0.2.0-setup.exe
";
        assert_eq!(
            parse_sha256_sums(sums, "vesper-engine-0.2.0-x64.msi").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(
            parse_sha256_sums(sums, "vesper-engine-0.2.0-setup.exe").as_deref(),
            Some("fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210")
        );
        assert_eq!(
            parse_github_sha256_digest(
                "sha256:0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef"
            )
            .as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(parse_github_sha256_digest("sha512:abc"), None);
    }

    #[test]
    fn extracts_and_transactionally_replaces_sibling_portable_binaries() {
        let work = tempfile::tempdir().unwrap();
        let install_dir = work.path().join("install");
        fs::create_dir_all(&install_dir).unwrap();

        // Seed existing old binaries.
        fs::write(install_dir.join("vesper-daemon.exe"), b"old-daemon").unwrap();
        fs::write(install_dir.join("vesper-ui.exe"), b"old-ui").unwrap();
        fs::write(install_dir.join("vesper-cli.exe"), b"old-cli").unwrap();

        // Build a portable release zip containing new versions of all 3 binaries.
        let zip_path = work.path().join("vesper-engine-0.2.0-windows-x64.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            for (name, body) in [
                ("vesper-daemon.exe", b"new-daemon".as_slice()),
                ("vesper-ui.exe", b"new-ui".as_slice()),
                ("vesper-cli.exe", b"new-cli".as_slice()),
            ] {
                zip.start_file(name, opts).unwrap();
                zip.write_all(body).unwrap();
            }
            zip.finish().unwrap();
        }

        // Simulate running from an unrelated binary name so all 3 go through `MoveAll`.
        let fake_running_exe = install_dir.join("updater-harness.exe");
        let replaced =
            apply_portable_zip_to_dir(&zip_path, &install_dir, &fake_running_exe).unwrap();

        assert_eq!(
            replaced,
            vec!["vesper-cli.exe", "vesper-daemon.exe", "vesper-ui.exe"]
        );
        assert_eq!(
            fs::read(install_dir.join("vesper-daemon.exe")).unwrap(),
            b"new-daemon"
        );
        assert_eq!(
            fs::read(install_dir.join("vesper-ui.exe")).unwrap(),
            b"new-ui"
        );
        assert_eq!(
            fs::read(install_dir.join("vesper-cli.exe")).unwrap(),
            b"new-cli"
        );
    }
}
