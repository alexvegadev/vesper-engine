use std::fs::{self, File};
use std::io::Read;
#[cfg(feature = "archive")]
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vesper_protocol::{VideoFit, WallpaperSource};
#[cfg(feature = "archive")]
use zip::write::SimpleFileOptions;
#[cfg(feature = "archive")]
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::CatalogError;

/// Current `project.json` package schema version.
pub const PACKAGE_SCHEMA_VERSION: u32 = 1;

/// Standard manifest filename inside every Vesper wallpaper package directory.
pub const PROJECT_MANIFEST_FILE: &str = "project.json";

/// Maximum total uncompressed size accepted when importing a `.vesper` archive (250 MiB).
pub const MAX_ARCHIVE_UNCOMPRESSED_BYTES: u64 = 250 * 1024 * 1024;

/// Media type of a Vesper wallpaper package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageKind {
    Video,
    Web,
    Image,
    Shader,
}

/// Manifest stored in `<package_dir>/project.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VesperPackageManifest {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    pub kind: PackageKind,
    /// Relative path inside the package directory (e.g. `assets/loop.mp4`, `index.html`, `assets/bg.jpg`)
    /// or built-in shader ID when `kind == Shader`.
    pub entry: String,
    #[serde(default)]
    pub preview: Option<String>,
    #[serde(default)]
    pub fit: VideoFit,
    #[serde(default = "default_true")]
    pub muted: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub accent_hex: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
}

fn default_schema_version() -> u32 {
    PACKAGE_SCHEMA_VERSION
}

fn default_true() -> bool {
    true
}

/// Validated, ready-to-apply wallpaper package loaded from disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPackage {
    pub root_dir: PathBuf,
    pub manifest: VesperPackageManifest,
    pub source: WallpaperSource,
}

/// Default per-user packages directory (`%LOCALAPPDATA%\vesper-engine\packages`).
pub fn default_packages_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("vesper-engine")
        .join("packages")
}

/// Validate that a package-relative asset path cannot escape the package root directory.
pub fn validate_relative_asset_path(raw: &str) -> Result<PathBuf, CatalogError> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(CatalogError::UnsafePath {
            path: raw.to_string(),
            reason: "path is empty or contains null byte".into(),
        });
    }
    let p = Path::new(raw);
    if p.is_absolute() {
        return Err(CatalogError::UnsafePath {
            path: raw.to_string(),
            reason: "absolute paths are forbidden inside project.json".into(),
        });
    }

    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CatalogError::UnsafePath {
                    path: raw.to_string(),
                    reason: "path traversal or drive prefix is forbidden".into(),
                });
            }
        }
    }

    if clean.as_os_str().is_empty() {
        return Err(CatalogError::UnsafePath {
            path: raw.to_string(),
            reason: "path resolves to empty".into(),
        });
    }

    Ok(clean)
}

/// Load and strictly validate a Vesper wallpaper package directory containing `project.json`.
pub fn load_package_dir(dir: &Path) -> Result<InstalledPackage, CatalogError> {
    let manifest_path = dir.join(PROJECT_MANIFEST_FILE);
    if !manifest_path.exists() {
        return Err(CatalogError::InvalidPackage {
            path: dir.display().to_string(),
            reason: "missing project.json manifest".into(),
        });
    }

    let raw = fs::read_to_string(&manifest_path)?;
    let manifest: VesperPackageManifest = serde_json::from_str(&raw)?;
    if manifest.schema_version != PACKAGE_SCHEMA_VERSION {
        return Err(CatalogError::InvalidPackage {
            path: dir.display().to_string(),
            reason: format!(
                "unsupported schema_version {} (expected {})",
                manifest.schema_version, PACKAGE_SCHEMA_VERSION
            ),
        });
    }

    let canonical_root = fs::canonicalize(dir)?;

    let source = match manifest.kind {
        PackageKind::Shader => WallpaperSource::Shader {
            id: manifest.entry.clone(),
        },
        PackageKind::Video | PackageKind::Web | PackageKind::Image => {
            let rel = validate_relative_asset_path(&manifest.entry)?;
            let candidate = dir.join(&rel);
            if !candidate.exists() {
                return Err(CatalogError::InvalidPackage {
                    path: dir.display().to_string(),
                    reason: format!("entry asset '{}' does not exist", manifest.entry),
                });
            }
            let canonical_entry = fs::canonicalize(&candidate)?;
            if !canonical_entry.starts_with(&canonical_root) {
                return Err(CatalogError::UnsafePath {
                    path: manifest.entry.clone(),
                    reason: "resolved entry escapes package directory".into(),
                });
            }

            // Optional SHA-256 verification if declared in project.json.
            if let Some(expected_hex) = &manifest.sha256 {
                let actual_hex = sha256_file(&canonical_entry)?;
                if !actual_hex.eq_ignore_ascii_case(expected_hex) {
                    return Err(CatalogError::ChecksumMismatch {
                        expected: expected_hex.clone(),
                        actual: actual_hex,
                    });
                }
            }

            let entry_str = strip_win_verbatim(&canonical_entry);
            match manifest.kind {
                PackageKind::Video => WallpaperSource::Video {
                    path: entry_str,
                    fit: manifest.fit,
                    muted: manifest.muted,
                },
                PackageKind::Web => WallpaperSource::Web {
                    url: entry_str,
                    muted: manifest.muted,
                },
                PackageKind::Image => WallpaperSource::Image {
                    path: entry_str,
                    fit: manifest.fit,
                },
                PackageKind::Shader => unreachable!(),
            }
        }
    };

    Ok(InstalledPackage {
        root_dir: PathBuf::from(strip_win_verbatim(&canonical_root)),
        manifest,
        source,
    })
}

/// Scan a packages root directory and load all valid `project.json` wallpaper packages.
pub fn scan_packages_dir(root: &Path) -> Vec<InstalledPackage> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut pkgs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() && p.join(PROJECT_MANIFEST_FILE).exists() {
            if let Ok(pkg) = load_package_dir(&p) {
                pkgs.push(pkg);
            }
        }
    }
    pkgs.sort_by(|a, b| a.manifest.title.cmp(&b.manifest.title));
    pkgs
}

/// Pack a validated wallpaper package directory into a portable `.vesper` ZIP archive.
#[cfg(feature = "archive")]
pub fn pack_vesper_archive(package_dir: &Path, archive_out: &Path) -> Result<u64, CatalogError> {
    let _ = load_package_dir(package_dir)?;
    if let Some(parent) = archive_out.parent() {
        fs::create_dir_all(parent)?;
    }

    let file = File::create(archive_out)?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let mut total_written = 0u64;
    add_dir_recursive(package_dir, package_dir, &mut zip, options, &mut total_written)?;
    zip.finish().map_err(|e| CatalogError::Archive(e.to_string()))?;
    Ok(total_written)
}

#[cfg(feature = "archive")]
fn add_dir_recursive(
    root: &Path,
    current: &Path,
    zip: &mut ZipWriter<File>,
    options: SimpleFileOptions,
    total_written: &mut u64,
) -> Result<(), CatalogError> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .map_err(|e| CatalogError::Archive(e.to_string()))?;
        let rel_str = rel.to_string_lossy().replace('\\', "/");

        if path.is_dir() {
            add_dir_recursive(root, &path, zip, options, total_written)?;
        } else if path.is_file() {
            zip.start_file(&rel_str, options)
                .map_err(|e| CatalogError::Archive(e.to_string()))?;
            let mut f = File::open(&path)?;
            let mut buf = [0u8; 32 * 1024];
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                zip.write_all(&buf[..n])?;
                *total_written += n as u64;
            }
        }
    }
    Ok(())
}

/// Safely extract and validate a `.vesper` ZIP archive into `packages_root/<id>/`.
///
/// Enforces zip-slip path traversal protection, uncompressed size caps, and `project.json` validation.
#[cfg(feature = "archive")]
pub fn unpack_vesper_archive(
    archive_path: &Path,
    packages_root: &Path,
) -> Result<InstalledPackage, CatalogError> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file).map_err(|e| CatalogError::Archive(e.to_string()))?;

    // Stage into a temporary directory first so interrupted/invalid imports leave zero debris.
    let staging = packages_root.join(format!(
        ".staging-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&staging)?;

    let extract_res = (|| -> Result<InstalledPackage, CatalogError> {
        let mut total_uncompressed = 0u64;
        for i in 0..archive.len() {
            let mut item = archive
                .by_index(i)
                .map_err(|e| CatalogError::Archive(e.to_string()))?;
            if item.is_dir() {
                continue;
            }
            let rel = validate_relative_asset_path(item.name())?;
            total_uncompressed = total_uncompressed.saturating_add(item.size());
            if total_uncompressed > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
                return Err(CatalogError::DownloadRejected(
                    "archive exceeds maximum allowed uncompressed size (250 MiB)".into(),
                ));
            }
            let dest = staging.join(&rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&dest)?;
            std::io::copy(&mut item, &mut out)?;
        }

        let validated = load_package_dir(&staging)?;
        let safe_folder = sanitize_id(&validated.manifest.id);
        let final_dir = packages_root.join(safe_folder);
        if final_dir.exists() {
            fs::remove_dir_all(&final_dir)?;
        }
        fs::rename(&staging, &final_dir)?;
        load_package_dir(&final_dir)
    })();

    if extract_res.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    extract_res
}

pub fn sha256_file(path: &Path) -> Result<String, std::io::Error> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn sanitize_id(raw: &str) -> String {
    let s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    if s.is_empty() {
        "wallpaper".into()
    } else {
        s
    }
}

pub fn strip_win_verbatim(path: &Path) -> String {
    let s = path.to_string_lossy().to_string();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal_and_absolute_paths() {
        assert!(validate_relative_asset_path("../evil.mp4").is_err());
        assert!(validate_relative_asset_path("assets/../../secret.txt").is_err());
        assert!(validate_relative_asset_path(r"C:\Windows\System32\cmd.exe").is_err());
        assert!(validate_relative_asset_path("/etc/passwd").is_err());
        assert!(validate_relative_asset_path("assets/loop.mp4").is_ok());
    }

    #[cfg(feature = "archive")]
    #[test]
    fn pack_and_unpack_vesper_archive_roundtrip_with_sha256() {
        let tmp_root = std::env::temp_dir().join(format!(
            "vesper-pkg-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let src_pkg = tmp_root.join("src-pkg");
        let assets_dir = src_pkg.join("assets");
        fs::create_dir_all(&assets_dir).unwrap();

        let html_path = assets_dir.join("index.html");
        fs::write(&html_path, "<html><body>Hello Vesper</body></html>").unwrap();
        let digest = sha256_file(&html_path).unwrap();

        let manifest = VesperPackageManifest {
            schema_version: PACKAGE_SCHEMA_VERSION,
            id: "demo-web-bg".into(),
            title: "Demo Web BG".into(),
            author: "Vesper Test".into(),
            description: "Unit test package".into(),
            kind: PackageKind::Web,
            entry: "assets/index.html".into(),
            preview: None,
            fit: VideoFit::Cover,
            muted: true,
            tags: vec!["webgl".into()],
            license: Some("MIT".into()),
            source_url: None,
            accent_hex: Some("#1CD6AD".into()),
            sha256: Some(digest),
        };
        fs::write(
            src_pkg.join(PROJECT_MANIFEST_FILE),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let archive = tmp_root.join("demo.vesper");
        let packed_bytes = pack_vesper_archive(&src_pkg, &archive).unwrap();
        assert!(packed_bytes > 0);

        let install_root = tmp_root.join("installed");
        let installed = unpack_vesper_archive(&archive, &install_root).unwrap();
        assert_eq!(installed.manifest.id, "demo-web-bg");
        assert!(matches!(installed.source, WallpaperSource::Web { .. }));

        let scanned = scan_packages_dir(&install_root);
        assert_eq!(scanned.len(), 1);

        let _ = fs::remove_dir_all(&tmp_root);
    }
}
