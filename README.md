<div align="center">

# Vesper Engine

**A lightweight, native Rust live wallpaper engine for Windows 10 & Windows 11.**

[![CI](https://github.com/alexvegadev/vesper-engine/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/alexvegadev/vesper-engine/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/alexvegadev/vesper-engine?include_prereleases&label=Release)](https://github.com/alexvegadev/vesper-engine/releases)
[![Language](https://img.shields.io/badge/Rust-2024%20Edition-orange?logo=rust)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-0078D6?logo=windows)](https://www.microsoft.com/windows)
[![Renderer](https://img.shields.io/badge/GPU-wgpu%20%7C%20DirectX%2012%20%7C%20D3D11VA-6E56CF)](https://wgpu.rs/)
[![UI](https://img.shields.io/badge/UI-iced%20(GPU%20Frameless)-38BDF8)](https://iced.rs/)
[![License: MIT](https://img.shields.io/badge/License-MIT-22C55E.svg)](LICENSE)

*GPU-accelerated shaders, hardware-decoded videos, interactive WebView2 scenes, WASAPI audio reactivity, and automatic fullscreen/battery pausing — engineered as a split daemon + frameless native UI.*

</div>

---

## Key Features

- **Windows 10 & Windows 11 24H2+ Desktop Integration**
  - Detects both classic `WorkerW` and Windows 11 24H2+ raised `Progman` hierarchies (`SHELLDLL_DefView` + `WorkerW` siblings).
  - Full `PerMonitorV2` DPI awareness, per-monitor independent wallpapers, and automatic recovery across `explorer.exe` restarts (`TaskbarCreated`), display topology changes, and display power events.
- **Four Native Wallpaper Backends**
  - **WGSL Shaders (`wgpu` / DirectX 12):** Built-in 60 FPS cursor-parallax and audio-reactive shaders (`vesper-aurora`, `vesper-waves`, `vesper-dusk`, `vesper-spectrum`).
  - **Hardware Video (`Media Foundation` + `D3D11VA`):** Zero-DLL native GPU decoding for MP4, WebM, MKV, and MOV with `cover`, `contain`, and `stretch` aspect modes.
  - **Interactive Web (`Edge WebView2`):** Sandboxed HTML5 / CSS / JS / WebGL wallpapers with automatic suspension when paused.
  - **High-DPI Images (`wgpu`):** Native PNG, JPEG, and WebP rendering with real-time accent extraction.
- **Zero-Interference Resource Control (`vesper-watcher`)**
  - Automatically pauses or throttles rendering when fullscreen games/apps run (`SHQueryUserNotificationState` + foreground DWM bounds), Windows locks (`WTS`), displays turn off, or the laptop runs on battery / Battery Saver.
  - Composable pause reasons (`manual`, `fullscreen`, `session_lock`, `display_off`, `battery`) ensure independent triggers never clobber one another.
- **WASAPI Audio & Adaptive WCAG Theming**
  - Lock-free 512-point `rustfft` WASAPI loopback spectrum analyzer feeding 16-band bass/mid/treble uniforms into shaders.
  - Optional automatic wallpaper muting (`IAudioSessionManager2`) with hysteresis whenever another application plays audible sound.
  - Real-time dominant accent extraction guaranteed to meet **WCAG 2.1 AA (≥ 4.5:1)** contrast, plus opt-in Windows DWM accent sync that safely backs up and restores your original registry colors.
- **Resident Startup Daemon, System Tray & On-Demand GPU UI**
  - Single lightweight background process (`vesper-daemon.exe`) at Windows logon owning the desktop surfaces, dynamic Windows system tray icon, and global **`Ctrl + Alt + Space`** hotkey — zero idle UI RAM/VRAM.
  - Built-in Windows startup management (`HKCU\...\Run` + Task Manager `StartupApproved` detection) toggleable from Settings, the system tray menu, and `vesper-cli startup`.
  - Single-instance frameless `iced` (`wgpu`) control center and Quick Switcher HUD launched on demand and cleanly exited on close.
- **Online Catalogs, `.vesper` Packages & Verified Updates**
  - Built-in **MotionBGS** (4K/HD live MP4), **LiveWallpapers4Free** (live MP4), **Wallhaven** (UHD art), **Bing Daily** (daily UHD), and **DenverCoder1** (minimalist collection) catalogs — matching Aura's built-in sources with live GPU thumbnail previews, streaming downloads, and SHA-256 verification.
  - Portable `project.json` wallpaper packages and `.vesper` archives with path-traversal and zip-slip protection.
  - GitHub Releases SemVer update checker with `SHA256SUMS.txt` verification and NSIS / WiX v4 MSI installer definitions.

---

## Architecture

Vesper Engine separates desktop rendering from user interface and CLI tooling over a local-only Windows Named Pipe (`\\.\pipe\vesper-engine-v1`, versioned NDJSON IPC):

```mermaid
flowchart LR
    UI["vesper-ui\nOn-Demand Frameless iced GUI + HUD"] -->|Named Pipe IPC| Daemon
    CLI["vesper-cli\nCLI & Diagnostics"] -->|Named Pipe IPC| Daemon

    subgraph Daemon["vesper-daemon (Single-Instance Resident Process)"]
        Host["vesper-host\nProgman / WorkerW / DPI / Startup"]
        Tray["System Tray + Ctrl+Alt+Space Hotkey\n(Dedicated Win32 Thread)"]
        Render["vesper-render\nwgpu DX12 + MF D3D11VA + WebView2"]
        Watcher["vesper-watcher\nFullscreen / Battery / Lock"]
        Audio["vesper-audio\nWASAPI FFT + Auto-Mute"]
        Theme["vesper-theme\nWCAG AA Palette + DWM Sync"]
    end

    Tray -.->|Activate / Spawn| UI
    Catalog["vesper-catalog\nBing / Wallhaven / .vesper / Updater"] --> UI
    Catalog --> CLI
    Catalog --> Daemon
```

### Workspace Layout

| Crate | Purpose |
| :--- | :--- |
| [`crates/vesper-daemon`](crates/vesper-daemon) | Resident single-instance background service owning desktop surfaces, system tray, global hotkey, render loop, and IPC server |
| [`crates/vesper-ui`](crates/vesper-ui) | Single-instance, on-demand GPU-accelerated frameless `iced` control center and `Ctrl+Alt+Space` Quick Switcher HUD |
| [`crates/vesper-cli`](crates/vesper-cli) | Scriptable CLI controller (`--json` supported), Windows startup manager, and Explorer desktop topology prober |
| [`crates/vesper-host`](crates/vesper-host) | Win32 `Progman`/`WorkerW` attachment (Win10 & Win11 24H2+), `PerMonitorV2` DPI, shared app icon, Windows logon startup registry, and display/session events |
| [`crates/vesper-render`](crates/vesper-render) | Unified render backend: `wgpu` WGSL shaders & images, Media Foundation D3D11VA video, and Edge WebView2 |
| [`crates/vesper-watcher`](crates/vesper-watcher) | Fullscreen game/app detection, battery/Battery Saver rules, and composable pause policy engine |
| [`crates/vesper-audio`](crates/vesper-audio) | WASAPI loopback capture, 16-band `rustfft` spectrum analysis, and external-audio auto-mute |
| [`crates/vesper-theme`](crates/vesper-theme) | Frame accent extraction, WCAG 2.1 AA contrast solver, and reversible Windows DWM accent sync |
| [`crates/vesper-catalog`](crates/vesper-catalog) | Bing Daily & Wallhaven clients, `project.json` / `.vesper` packager, and GitHub Releases updater |
| [`crates/vesper-protocol`](crates/vesper-protocol) | Versioned NDJSON IPC schema shared across daemon, UI, and CLI |

---

## Quick Start

### Requirements

- **OS:** Windows 10 (1903+) or Windows 11 (including 24H2+ / Build 26100+), x64
- **GPU:** DirectX 12 or Vulkan capable graphics adapter
- **WebView2:** Microsoft Edge WebView2 Runtime (pre-installed on Windows 11) for HTML/WebGL wallpapers
- **Build Toolchain:** Rust `1.85+` (Edition 2024) with the MSVC target (`x86_64-pc-windows-msvc`)

### Video compatibility

Vesper plays videos through Windows Media Foundation. If Windows can't decode a video such as an HEVC MP4, Vesper can use an optional FFmpeg build with `libx264`. Place `ffmpeg.exe` beside `vesper-daemon.exe` or on `PATH`.

The first time a video needs conversion, Vesper shows its catalog preview while FFmpeg prepares an H.264 copy. The original stays untouched. Vesper reuses copies in `%LOCALAPPDATA%\vesper-engine\cache\video`. If no decoder or compatible copy is available and FFmpeg is missing, the preview stays visible. Files without a preview fall back to the default shader.

### Build from Source

```powershell
git clone https://github.com/alexvegadev/vesper-engine.git
cd vesper-engine

# Run the full test suite (39 tests across all crates)
cargo test --workspace

# Build optimized release binaries
cargo build --workspace --release
```

This produces three binaries in `target\release\`:
- `vesper-daemon.exe` — Background wallpaper engine
- `vesper-ui.exe` — Frameless GUI, system tray, and Quick Switcher HUD
- `vesper-cli.exe` — Command-line controller and diagnostic tool

### Run Vesper Engine

```powershell
# Start the resident background daemon (attaches wallpaper + system tray + Ctrl+Alt+Space)
Start-Process .\target\release\vesper-daemon.exe

# Or launch the frameless control center directly (auto-starts vesper-daemon if offline)
Start-Process .\target\release\vesper-ui.exe
```

> **Tip:** Closing `vesper-ui` exits the UI process cleanly to free all UI GPU/RAM while `vesper-daemon` keeps your wallpaper and system tray active. Press **`Ctrl + Alt + Space`** anytime to summon the floating Quick Switcher HUD on the monitor under your cursor, or run `vesper-daemon.exe --windowed` to preview in a normal window without attaching to the desktop.

---

## CLI Reference

All `vesper-cli` commands accept `--json` for scripting and `--pipe <name>` to target an isolated daemon instance.

```powershell
# Inspect daemon health, GPU, FPS, watcher state, audio levels, and WCAG accent
.\target\release\vesper-cli.exe status

# Apply built-in shaders, hardware-decoded videos, interactive web pages, or images
.\target\release\vesper-cli.exe apply vesper-spectrum
.\target\release\vesper-cli.exe apply vesper-aurora --monitor "\\.\DISPLAY2"
.\target\release\vesper-cli.exe apply-video C:\Videos\loop.mp4 --fit cover
.\target\release\vesper-cli.exe apply-web examples\constellation-web\index.html
.\target\release\vesper-cli.exe apply-image C:\Pictures\wallpaper.png

# Browse all 5 Aura wallpaper sources together or individually (with one-click apply)
.\target\release\vesper-cli.exe catalog all
.\target\release\vesper-cli.exe catalog motionbgs "cyberpunk" --apply-first
.\target\release\vesper-cli.exe catalog livewallpapers4free --apply-first
.\target\release\vesper-cli.exe catalog bing --count 5 --apply-today
.\target\release\vesper-cli.exe catalog wallhaven "aurora" --apply-first
.\target\release\vesper-cli.exe catalog denvercoder1 "mountain"

# Manage wallpaper packages & .vesper archives
.\target\release\vesper-cli.exe package inspect examples\constellation-web
.\target\release\vesper-cli.exe package apply examples\constellation-web
.\target\release\vesper-cli.exe package pack examples\constellation-web constellation.vesper
.\target\release\vesper-cli.exe package install constellation.vesper

# Control playback, watcher rules, WASAPI audio, and Windows DWM accent sync
.\target\release\vesper-cli.exe fps 60
.\target\release\vesper-cli.exe policy --fullscreen true --session-lock true --battery throttle:30
.\target\release\vesper-cli.exe audio --loopback true --auto-mute true
.\target\release\vesper-cli.exe auto-theme true

# Diagnose Windows Explorer Progman/WorkerW desktop hierarchy (no daemon required)
.\target\release\vesper-cli.exe probe --spawn-workerw

# Manage Windows logon startup (HKCU\...\Run + Task Manager StartupApproved sync)
.\target\release\vesper-cli.exe startup status
.\target\release\vesper-cli.exe startup enable
.\target\release\vesper-cli.exe startup disable

# Check for updates or cleanly stop the daemon and restore the native Windows wallpaper
.\target\release\vesper-cli.exe update
.\target\release\vesper-cli.exe shutdown
```

---

## Wallpaper Packages (`project.json` & `.vesper`)

Vesper supports self-contained wallpaper packages defined by a `project.json` manifest (see [`examples/constellation-web`](examples/constellation-web)):

```json
{
  "schema_version": 1,
  "id": "vesper-interactive-constellation",
  "title": "Interactive Constellation",
  "author": "Vesper Engine Contributors",
  "description": "Sample interactive HTML5 Canvas particle constellation package for Edge WebView2.",
  "kind": "web",
  "entry": "index.html",
  "fit": "cover",
  "muted": true,
  "tags": ["web", "canvas", "interactive", "sample"],
  "license": "MIT",
  "accent_hex": "#48A8FF"
}
```

Supported `kind` values: `"shader"`, `"video"`, `"web"`, and `"image"`. Pack any directory with `vesper-cli package pack <dir> <out.vesper>` to create a shareable `.vesper` archive.

---

## Configuration & Data Paths

| Purpose | Location |
| :--- | :--- |
| Daemon configuration | `%APPDATA%\vesper-engine\config.toml` |
| UI library & preferences | `%APPDATA%\vesper-engine\library.json` |
| Installed & downloaded packages | `%LOCALAPPDATA%\vesper-engine\packages\` |
| Default IPC Named Pipe | `\\.\pipe\vesper-engine-v1` (local clients only) |

---

## Packaging, Releases & Contributing

The release script creates a portable Windows x64 archive and `dist/SHA256SUMS.txt`. It also builds the NSIS installer when `makensis` is on `PATH` and the MSI when `wix` is on `PATH`. For MSI builds, install the matching WiX v4 UI extension once with `wix extension add --global WixToolset.UI.wixext/4.0.5` (for WiX 4.0.5).

```powershell
powershell -ExecutionPolicy Bypass -File installer\package-release.ps1 -Version 0.1.0
```

Installer definitions live in [`installer/vesper-engine.nsi`](installer/vesper-engine.nsi) and [`installer/vesper-engine.wxs`](installer/vesper-engine.wxs). Official releases are built and published automatically via GitHub Actions when a SemVer tag (`vX.Y.Z`) is pushed — see [`CONTRIBUTING.md`](CONTRIBUTING.md) for the Gitflow branching model and release checklist.

---

## License

Licensed under the [MIT License](LICENSE).
