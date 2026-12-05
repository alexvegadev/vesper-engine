# Live Wallpaper App Plan in Rust for Windows

Technical plan and roadmap for building a live wallpaper application in **Rust** focused on **Windows 10/11**, inspired by the efficiency and native experience of [Aura](https://github.com/antwny/aura) alongside the rendering engines, shaders, and audio reactivity of **Wallpaper Engine**.

## 1. Vision and Project Pillars

The goal is to build a lightweight, native engine that never penalizes gaming performance or laptop battery life, while delivering interactive backgrounds and automatic system theming.

### Direct Inspiration from Aura
* **Zero GPU usage in games:** Immediate detection of fullscreen applications or heavy 3D workloads to pause decoding and completely free up GPU and VRAM.
* **Smart power saving:** Automatic pause or FPS throttling when running on battery, plus automatic background muting whenever another application plays audio.
* **Quick Switcher HUD and CLI:** A fast floating switcher summoned via a global hotkey on the active monitor, paired with a command-line interface (`next`, `pause`, `apply`, `status`) for scripting and automation.
* **Dynamic auto-theming:** Dominant palette extraction from the active wallpaper with WCAG contrast checking to sync Windows accent colors.
* **Built-in online catalogs:** Asynchronous in-app browsing and downloading from open sources such as Wallhaven, Bing Daily, and MotionBGS without relying on external storefronts.

### Inspiration from Wallpaper Engine
* **Multiple rendering backends:** Unified support for video (MP4, WebM, MKV), real-time 2D/3D shader scenes, and interactive web wallpapers (HTML/CSS/JS/WebGL).
* **System reactivity:** Real-time audio spectrum visualizers and parallax or particle effects that respond to cursor position across the desktop.
* **Per-monitor and per-app rules:** Independent profiles per display, scheduled playlist rotation, and custom pause or mute rules based on the foreground window.

## 2. System Architecture

The application is split into a silent background daemon (`tokio`), a graphics host attached behind Windows desktop icons, and a lightweight native Rust interface.

```mermaid
flowchart LR
    UI["UI & Quick HUD (iced + Hotkey + Tray)"] --> Daemon["Daemon Core (tokio + Named Pipes)"]
    Watcher["Win32 Watcher (Fullscreen + Battery)"] --> Daemon
    Daemon --> Backends["Render Backends (wgpu · Video · WebView2)"]
    Daemon --> Host["Desktop Host (Progman / WorkerW)"]
    Daemon --> AudioTheme["Audio & Theme (WASAPI + DWM Sync)"]
    Backends --> Host
```

### Core Components
* **Daemon Core:** Orchestrates wallpaper lifecycles, manages persistent configuration, coordinates inter-process communication (IPC) over Windows Named Pipes, and runs scheduled rotations.
* **Win32 Watcher:** Monitors power state changes, session lock events, display hotplugging, and foreground fullscreen status.
* **Desktop Host:** Manages windows parented behind `SHELLDLL_DefView` on each display and preserves proper Z-order without appearing in `Alt+Tab`.
* **Render Backends:** Abstracts the visual source (hardware video decoder, `wgpu` pipeline, or embedded WebView2 instance) behind a unified interface for pause, resume, resize, and volume control.
* **Audio & Theme:** Captures system audio to drive reactive shaders, detects active audio sessions for auto-muting, and updates Windows accent colors.

## 3. Recommended Rust Stack for Windows

| Subsystem | Recommended Crates | Role on Windows |
| :--- | :--- | :--- |
| Win32 API | `windows`, `windows-sys` | `WorkerW` windowing, displays, battery, hotkeys, and DWM registry |
| Graphics & Shaders | `wgpu`, `winit`, `bytemuck` | Native DirectX 12 2D/3D engine, WGSL shaders, and post-processing |
| Video | `ffmpeg-next` or `libmpv2` | Hardware decoding (D3D11VA/DXVA2) to GPU textures |
| Web Wallpapers | `webview2-com` | Lightweight Edge WebView2 instance embedded on the desktop |
| Audio & FFT | `wasapi`, `rustfft` | Real-time loopback capture and active audio session detection |
| UI & Tray | `iced`, `tray-icon`, `global-hotkey` | Aura-style GUI, translucent Quick Switcher HUD, and system tray icon |
| Async & Network | `tokio`, `reqwest`, `serde` | Daemon concurrency, catalog downloads, and JSON manifests |

For the graphical interface, `iced` preserves the same architectural foundation used by Aura (whose `libcosmic` toolkit is built on `iced`), keeping binaries compact with near-instant startup compared to embedded-browser UIs.

## 4. Critical Technical Challenges on Windows

### Injection Behind Desktop Icons (`Progman` and `WorkerW`)
The classic approach locates the `Progman` window, sends the undocumented `0x052C` message to spawn a `WorkerW` window behind `SHELLDLL_DefView`, and attaches the render window via `SetParent`. However, on **Windows 11 24H2 and newer builds**, Microsoft altered `Progman`'s internal hierarchy with raised DirectComposition layers, meaning `WorkerW` can be created as a direct child of `Progman` rather than a sibling. The `Desktop Host` module must inspect the OS build number, dynamically resolve the right parent `HWND`, and apply `WS_EX_NOACTIVATE` and `WS_EX_TOOLWINDOW`.

### Reliable Game and Fullscreen Detection
To guarantee zero impact during gaming, combine two checks every 250–500 ms:
1. **`SHQueryUserNotificationState`:** Detects system states such as `QUNS_RUNNING_D3D_FULL_SCREEN` (exclusive fullscreen) or `QUNS_BUSY`.
2. **Foreground window inspection:** Compares `GetWindowRect` of `GetForegroundWindow` against the monitor bounds (`GetMonitorInfoW`) to catch *Borderless Windowed* games.

When paused, the backend should halt the render loop and suspend video decoding to free memory bandwidth and hardware decoder resources.

### Reactive Audio and Auto-Mute Without MPRIS
Since Windows lacks MPRIS, **WASAPI** (`IAudioClient` in *loopback* mode) captures system output with minimal latency and feeds frequency bands via `rustfft`. In parallel, `IAudioSessionManager2` checks whether any other application has an active audio session so the wallpaper can automatically mute and restore its volume afterward.

### Mixed-DPI Multi-Monitor Setups
Declare `PerMonitorV2` DPI awareness in the executable manifest from day one. The most reliable strategy is creating an independent child `HWND` per `HMONITOR` returned by `EnumDisplayMonitors`, sharing the same `wgpu` device or video decoder whenever two displays show the same wallpaper.

## 5. Phased Development Roadmap

### Phase 1: Desktop Prototype and Core Daemon
* Set up a Cargo workspace with two main binaries (`daemon` and `cli`) communicating over Named Pipes.
* Implement `Progman`/`WorkerW` injection compatible with Windows 10 and Windows 11 (including 24H2+).
* Render a basic `wgpu` shader at a steady 60 FPS with initial multi-monitor support.

### Phase 2: Video Engine and Resource Controls
* Integrate `libmpv2` (for fast prototyping) or `ffmpeg-next` with D3D11VA for hardware-accelerated MP4 and WebM playback.
* Build the `Win32 Watcher` for automatic fullscreen pause, battery saver mode, and suspension on session lock (`WTSRegisterSessionNotification`).

### Phase 3: Native UI, System Tray, and Quick Switcher
* Build the local library, favorites, and settings window with `iced`.
* Add the system tray icon (`tray-icon`) and the floating Quick Switcher HUD triggered via `global-hotkey` on the cursor's active monitor.

### Phase 4: WASAPI Audio, WebView2, and Auto-Theming
* Add loopback capture with `rustfft` for audio-reactive shaders and auto-muting via `IAudioSessionManager2`.
* Integrate the optional `webview2-com` backend for interactive HTML/WebGL wallpapers.
* Implement WCAG palette extraction and synchronization with `HKCU\Software\Microsoft\Windows\DWM` (`AccentColor` / `ColorizationColor`).

### Phase 5: Online Catalogs, Packaging, and Updater
* Add async clients using `reqwest` for Wallhaven, Bing Daily, and open catalogs.
* Define a custom package format backed by a `project.json` manifest and asset directory.
* Build an MSI/NSIS installer and a self-updater connected to GitHub Releases.