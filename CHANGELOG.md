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

## [0.1.2] - 2026-12-20

### Added
- **Daemon-Owned System Tray & Global Hotkey (`vesper-daemon`):**
  - Moved the Windows system tray icon and `Ctrl+Alt+Space` global hotkey into `vesper-daemon` on a dedicated zero-wakeup Win32 `GetMessageW` thread so only one lightweight background process runs at logon (zero idle UI RAM/VRAM) and holding the right-click menu never stalls wallpaper rendering or IPC.
  - Dynamic tray menu and tooltip displaying live status/active scene, `Open Vesper Engine`, `Quick Switcher`, `Next Wallpaper`, dynamic `Pause/Resume Wallpaper` and `Mute/Unmute Audio` items, a live `Start with Windows` checkbox, and `Quit Vesper Engine` (cleanly closing both UI and daemon), plus debounced left-click open and middle-click pause toggle.
  - Added `--no-tray` CLI flag on `vesper-daemon` (also auto-disabled in `--windowed` preview mode).
- **Windows Logon Startup Management (`vesper-host`, `vesper-ui`, `vesper-cli`, `installer`):**
  - Added `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` startup management (`VesperEngineDaemon`) with Windows Task Manager `StartupApproved\Run` override detection/recovery, portable path-mismatch detection & repair, and automatic cleanup of legacy v0.1.2 `VesperEngineUI` entries.
  - Added a **Startup & System Tray** card in `vesper-ui` Settings, `Request::SetStartup` IPC command, and `vesper-cli startup status|enable|disable` (with `--json` support and offline registry fallback).
  - Embedded multi-size `vesper.ico` and Windows `VS_VERSION_INFO` (`FileDescription = "Vesper Engine"`) into `vesper-daemon.exe` and `vesper-ui.exe` for native presentation in Windows Task Manager Startup Apps.
  - Added bounded early-logon retry in `DesktopHost::new_desktop()` and `Shell_TrayWnd` readiness wait for reliable cold-boot attachment.
  - Aligned NSIS (`vesper-engine.nsi`) and WiX v4 MSI (`vesper-engine.wxs`) installers to register `vesper-daemon.exe` only for Windows startup.
- **Single-Instance On-Demand `vesper-ui`:**
  - Added per-pipe single-instance mutex (`Local\VesperEngineUi_<pipe>`) and local Named Pipe activation (`OpenMain`, `ToggleHud`, `Quit`) so re-launching `vesper-ui` or clicking the daemon tray icon focuses/unminimizes the existing window or toggles the Quick Switcher HUD without spawning duplicate processes.
  - `vesper-ui` now automatically starts `vesper-daemon.exe` on launch when offline (opt-out via `--no-auto-daemon`, with deprecated `--tray` flag kept as a compatibility shim).
- **In-App & CLI Self-Updater (`vesper-catalog`, `vesper-ui`, `vesper-cli`):**
  - Automatic GitHub Releases update detection and SHA-256-verified installer / in-place portable update execution (`vesper-cli update --install` and Settings UI).

### Changed
- Closing `vesper-ui` (`X`) now exits `vesper-ui.exe` cleanly (freeing 100% of UI RAM and GPU memory) while `vesper-daemon` keeps wallpapers and the system tray active, with an in-flight IPC guard so HUD-only wallpaper selections complete before exit.
- Removed `tray-icon` and `global-hotkey` dependencies from `vesper-ui` and moved the shared procedural icon generator into `vesper-host`.

### Performance
- **Zero-Copy Hardware Video Pipeline:** Added D3D11VA → DirectX 12 shared NT-handle texture interop with GPU fence sync, 64×36 GPU palette downsample, and double-buffered direct-pitch staging fallback.
- **Event-Driven ~0 Hz Idle Wakeups:** Replaced polling loops across `vesper-daemon`, `vesper-render` (WebView2), and `vesper-audio` (WASAPI `EVENTCALLBACK` + `Condvar` suspension) with `MsgWaitForMultipleObjectsEx` and `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`.
- **Dirty-Driven Rendering & Batched `wgpu`:** Skipped redundant presents for settled static images and unchanged video frames, batched multi-monitor draws into a single `CommandEncoder`/`queue.submit()`, optimized WGSL shaders, and added configurable `--shader-scale` (`0.25..=1.0`).
- **Audio FFT, Win32 Watchers & UI Caching:** Switched to a 256-pt real-packed FFT with wait-free `AtomicSpectrum`, short-circuited fullscreen geometry checks and cached COM/PID lookups, added cached UI vector icons, a 72-entry bounded thumbnail cache + 48 MiB pre-resized JPEG disk cache, persistent auto-reconnecting IPC, coalescing atomic config writes, and tuned `[profile.release]` with feature-gated `vesper-catalog` (reducing resident `vesper-daemon.exe` memory from 312 MB to 199 MB).

## [0.1.1] - 2026-12-06

### Fixed
- Hide visible console window when running `vesper-daemon.exe` or `vesper-ui.exe` on Windows 11 24H2+.

## [0.1.0] - 2026-12-06

### Added
- Split Windows daemon (`vesper-daemon`), frameless GPU UI + system tray + Quick Switcher HUD (`vesper-ui`), and scriptable CLI (`vesper-cli`) over Named Pipe NDJSON IPC.
- Win10 & Win11 24H2+ `Progman`/`WorkerW` desktop integration with `PerMonitorV2` DPI awareness and Explorer recovery (`vesper-host`).
- WGSL shaders (`wgpu` / DirectX 12), hardware-decoded video (`Media Foundation` + `D3D11VA`), interactive Edge WebView2 scenes, and high-DPI image rendering (`vesper-render`).
- Fullscreen, session lock, display off, and battery pause/throttle watcher (`vesper-watcher`).
- WASAPI loopback FFT spectrum analyzer, external-audio auto-mute (`vesper-audio`), and WCAG 2.1 AA adaptive accent extraction + reversible DWM sync (`vesper-theme`).
- Online wallpaper catalogs (MotionBGS, LiveWallpapers4Free, Wallhaven, Bing Daily, DenverCoder1), `.vesper` package manager, and GitHub Releases SHA-256 updater (`vesper-catalog`).
- Portable ZIP, NSIS, and WiX v4 MSI packaging definitions (`installer/`).

[Unreleased]: https://github.com/alexvegadev/vesper-engine/compare/v0.1.2...HEAD
[0.1.2]: https://github.com/alexvegadev/vesper-engine/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/alexvegadev/vesper-engine/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/alexvegadev/vesper-engine/releases/tag/v0.1.0
