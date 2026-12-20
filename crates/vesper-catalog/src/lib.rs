//! Phase 5 subsystem: Online wallpaper catalogs (`reqwest` for Wallhaven, Bing Daily,
//! and open JSON feeds), Vesper `project.json` wallpaper packages + `.vesper` archives,
//! and verified GitHub Releases self-updater.

#[cfg(feature = "network")]
pub mod catalog;
pub mod package;
#[cfg(feature = "updater")]
pub mod updater;

use thiserror::Error;

#[cfg(feature = "network")]
pub use catalog::{CatalogClient, CatalogEntry, CatalogProvider};
pub use package::{
    InstalledPackage, PACKAGE_SCHEMA_VERSION, PROJECT_MANIFEST_FILE, PackageKind,
    VesperPackageManifest, default_packages_dir, load_package_dir, scan_packages_dir,
    validate_relative_asset_path,
};
#[cfg(feature = "archive")]
pub use package::{pack_vesper_archive, unpack_vesper_archive};
#[cfg(feature = "updater")]
pub use updater::{
    DEFAULT_GITHUB_REPO, InstallMode, UpdateApplyOutcome, UpdateCheckResult, UpdateClient,
    VESPER_SUITE_BINARIES, VerifiedUpdate, apply_verified_update, default_update_staging_dir,
    detect_install_mode, restart_current_process,
};

#[derive(Debug, Error)]
pub enum CatalogError {
    #[cfg(feature = "network")]
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON parse error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid package '{path}': {reason}")]
    InvalidPackage { path: String, reason: String },
    #[error("security validation rejected path '{path}': {reason}")]
    UnsafePath { path: String, reason: String },
    #[error("download rejected: {0}")]
    DownloadRejected(String),
    #[error("checksum verification failed (expected {expected}, got {actual})")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("archive error: {0}")]
    Archive(String),
    #[error("update check error: {0}")]
    Update(String),
}
