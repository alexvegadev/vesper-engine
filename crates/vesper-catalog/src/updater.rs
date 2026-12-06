use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::CatalogError;

/// Default GitHub repository (`owner/repo`) queried for official releases.
pub const DEFAULT_GITHUB_REPO: &str = "vesper-engine/vesper-engine";

/// Maximum update installer payload size (200 MiB).
pub const MAX_UPDATE_BYTES: u64 = 200 * 1024 * 1024;

/// Result of checking GitHub Releases against the currently running SemVer version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub release_notes: String,
    pub asset_name: Option<String>,
    pub asset_download_url: Option<String>,
    pub checksums_url: Option<String>,
}

/// Staged, SHA-256-verified update installer ready to launch.
#[derive(Debug, Clone)]
pub struct VerifiedUpdate {
    pub version: String,
    pub file_path: PathBuf,
    pub sha256: String,
    pub verified_against_checksums: bool,
}

#[derive(Clone)]
pub struct UpdateClient {
    http: reqwest::Client,
}

impl UpdateClient {
    pub fn new() -> Result<Self, CatalogError> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("VesperEngine-Updater/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .build()?;
        Ok(Self { http })
    }

    /// Check GitHub Releases (`releases/latest`) for a newer SemVer release.
    pub async fn check_latest(
        &self,
        current_version: &str,
        repo: &str,
    ) -> Result<UpdateCheckResult, CatalogError> {
        let url = format!("https://api.github.com/repos/{repo}/releases/latest");
        let release: GitHubRelease = self
            .http
            .get(&url)
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        evaluate_github_release(current_version, release)
    }

    /// Download the Windows installer asset to a staging directory and verify its SHA-256 checksum
    /// against `SHA256SUMS.txt` when published alongside the release.
    pub async fn download_and_verify(
        &self,
        check: &UpdateCheckResult,
        staging_dir: &Path,
    ) -> Result<VerifiedUpdate, CatalogError> {
        let download_url = check
            .asset_download_url
            .as_deref()
            .ok_or_else(|| CatalogError::Update("release has no Windows x64 installer asset".into()))?;
        let asset_name = check
            .asset_name
            .as_deref()
            .unwrap_or("vesper-engine-setup.exe");

        if !download_url.starts_with("https://") {
            return Err(CatalogError::DownloadRejected(
                "refusing non-HTTPS update URL".into(),
            ));
        }

        // Fetch optional SHA256SUMS.txt before downloading the binary.
        let expected_sha256 = if let Some(sums_url) = &check.checksums_url {
            let text = self
                .http
                .get(sums_url)
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;
            parse_sha256_sums(&text, asset_name)
        } else {
            None
        };

        fs::create_dir_all(staging_dir)?;
        let safe_name = Path::new(asset_name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("vesper-update.exe");
        let part_path = staging_dir.join(format!("{safe_name}.part"));
        let final_path = staging_dir.join(safe_name);

        let mut resp = self
            .http
            .get(download_url)
            .send()
            .await?
            .error_for_status()?;

        let mut file = File::create(&part_path)?;
        let mut hasher = Sha256::new();
        let mut total = 0u64;

        while let Some(chunk) = resp.chunk().await? {
            total = total.saturating_add(chunk.len() as u64);
            if total > MAX_UPDATE_BYTES {
                drop(file);
                let _ = fs::remove_file(&part_path);
                return Err(CatalogError::DownloadRejected(
                    "update binary exceeds maximum allowed size".into(),
                ));
            }
            hasher.update(&chunk);
            file.write_all(&chunk)?;
        }
        file.flush()?;
        drop(file);

        let actual_sha256 = hex::encode(hasher.finalize());
        let verified = if let Some(expected) = expected_sha256 {
            if !actual_sha256.eq_ignore_ascii_case(&expected) {
                let _ = fs::remove_file(&part_path);
                return Err(CatalogError::ChecksumMismatch {
                    expected,
                    actual: actual_sha256,
                });
            }
            true
        } else {
            false
        };

        if final_path.exists() {
            let _ = fs::remove_file(&final_path);
        }
        fs::rename(&part_path, &final_path)?;

        Ok(VerifiedUpdate {
            version: check.latest_version.clone(),
            file_path: final_path,
            sha256: actual_sha256,
            verified_against_checksums: verified,
        })
    }
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

fn evaluate_github_release(
    current_version: &str,
    release: GitHubRelease,
) -> Result<UpdateCheckResult, CatalogError> {
    let cur_str = current_version.trim().trim_start_matches('v');
    let lat_str = release.tag_name.trim().trim_start_matches('v');

    let cur = Version::parse(cur_str)
        .map_err(|e| CatalogError::Update(format!("invalid current version '{cur_str}': {e}")))?;
    let lat = Version::parse(lat_str)
        .map_err(|e| CatalogError::Update(format!("invalid release tag '{}': {e}", release.tag_name)))?;

    // Prefer MSI > NSIS .exe > portable .zip for Windows x64.
    let installer = select_windows_asset(&release.assets);
    let checksums_url = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt") || a.name.ends_with(".sha256"))
        .map(|a| a.browser_download_url.clone());

    Ok(UpdateCheckResult {
        current_version: cur.to_string(),
        latest_version: lat.to_string(),
        update_available: lat > cur,
        release_url: release.html_url,
        release_notes: release.body,
        asset_name: installer.map(|a| a.name.clone()),
        asset_download_url: installer.map(|a| a.browser_download_url.clone()),
        checksums_url,
    })
}

fn select_windows_asset(assets: &[GitHubAsset]) -> Option<&GitHubAsset> {
    for suffix in [".msi", "-setup.exe", ".exe", "windows-x64.zip", ".zip"] {
        if let Some(a) = assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with(suffix))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_semver_update_and_prefers_msi_installer() {
        let release = GitHubRelease {
            tag_name: "v0.2.0".into(),
            html_url: "https://github.com/vesper-engine/vesper-engine/releases/tag/v0.2.0".into(),
            body: "Release notes".into(),
            assets: vec![
                GitHubAsset {
                    name: "vesper-engine-0.2.0-windows-x64.zip".into(),
                    browser_download_url: "https://example.com/vesper.zip".into(),
                },
                GitHubAsset {
                    name: "vesper-engine-0.2.0-x64.msi".into(),
                    browser_download_url: "https://example.com/vesper.msi".into(),
                },
                GitHubAsset {
                    name: "SHA256SUMS.txt".into(),
                    browser_download_url: "https://example.com/SHA256SUMS.txt".into(),
                },
            ],
        };

        let check = evaluate_github_release("0.1.0", release).unwrap();
        assert!(check.update_available);
        assert_eq!(check.latest_version, "0.2.0");
        assert_eq!(
            check.asset_name.as_deref(),
            Some("vesper-engine-0.2.0-x64.msi")
        );
        assert!(check.checksums_url.is_some());
    }

    #[test]
    fn parses_sha256sums_correctly() {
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
    }
}
