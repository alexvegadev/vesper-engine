# Changelog

All notable changes to Vesper Engine will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Gitflow branching workflow (`main`, `develop`, `feature/*`, `bugfix/*`, `release/*`, `hotfix/*`) and contributor documentation (`CONTRIBUTING.md`).
- Automated GitHub Actions CI (`ci.yml`) and Windows x64 GitHub Releases workflow (`release.yml`) producing portable `.zip`, NSIS `.exe`, WiX v4 `.msi`, and `SHA256SUMS.txt`.
- Release preparation helper script (`scripts/prepare-release.ps1`).

### Fixed
- Pointed the built-in self-updater default repository (`DEFAULT_GITHUB_REPO`) to `alexvegadev/vesper-engine`.

## [0.1.0] - 2026-12-06

### Added
- Split Windows daemon (`vesper-daemon`), frameless GPU UI + system tray + Quick Switcher HUD (`vesper-ui`), and scriptable CLI (`vesper-cli`) over Named Pipe NDJSON IPC.
- Win10 & Win11 24H2+ `Progman`/`WorkerW` desktop integration with `PerMonitorV2` DPI awareness and Explorer recovery (`vesper-host`).
- WGSL shaders (`wgpu` / DirectX 12), hardware-decoded video (`Media Foundation` + `D3D11VA`), interactive Edge WebView2 scenes, and high-DPI image rendering (`vesper-render`).
- Fullscreen, session lock, display off, and battery pause/throttle watcher (`vesper-watcher`).
- WASAPI loopback FFT spectrum analyzer, external-audio auto-mute (`vesper-audio`), and WCAG 2.1 AA adaptive accent extraction + reversible DWM sync (`vesper-theme`).
- Online wallpaper catalogs (MotionBGS, LiveWallpapers4Free, Wallhaven, Bing Daily, DenverCoder1), `.vesper` package manager, and GitHub Releases SHA-256 updater (`vesper-catalog`).
- Portable ZIP, NSIS, and WiX v4 MSI packaging definitions (`installer/`).

## [0.1.1] - 2026-12-06

### Added
- Fix visible console window when running `vesper-daemon.exe` or `vesper-ui.exe` on Windows 11 24H2+.

[Unreleased]: https://github.com/alexvegadev/vesper-engine/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/alexvegadev/vesper-engine/releases/tag/v0.1.0
