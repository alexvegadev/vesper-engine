# Vesper Engine — Performance Boost Analysis & Optimization Plan

This document analyzes concrete runtime, GPU/VRAM, CPU wakeup, memory, I/O, UI, and build-time performance bottlenecks across the `vesper-engine` workspace (v0.1.2) and lays out a prioritized, phased implementation plan.

---

## 1. Executive Summary & Impact Matrix

Vesper Engine's split `vesper-daemon` + `vesper-ui` architecture is cleanly structured, but auditing the hot paths reveals several high-leverage bottlenecks—most notably a **full GPU → CPU → GPU PCIe round-trip on every decoded video frame**, **60 FPS re-rendering of static images and WebView2 surfaces**, **multiple unconditional background polling loops (~165+ CPU wakeups/sec combined)**, **blocking COM/Win32 calls on the daemon's main render thread**, and **missing release build optimizations**.

| Priority | Area | Primary Bottleneck | Expected Impact | Effort |
| :---: | :--- | :--- | :--- | :---: |
| **P0** | Video Pipeline (`vesper-render`) | GPU → CPU staging `Map()` stall + row memcpy + CPU → GPU `write_texture` upload every frame | **60–85% lower CPU/GPU/PCIe load** during 1080p/4K video playback; **~66–100 MB less RAM/VRAM** per 4K stream | Medium–High |
| **P0** | Render Loop Pacing (`vesper-render`, `vesper-daemon`) | Static `Image` & `Web` wallpapers drive 60 FPS loop; `Video` re-presents duplicate frames | **95–99% lower daemon GPU/CPU** for static images & WebView2; **50%+ fewer GPU draws** for 24/30 FPS video | Low–Medium |
| **P0** | Background Wakeups (`webview`, `loopback`, `daemon`) | Unconditional 12 ms WebView2 sleep (83 Hz), 16 ms WASAPI sleep (62 Hz), 50 ms paused sleep (20 Hz) | **~165 Hz → ~0–3 Hz idle wakeups**; major laptop battery & gaming 1% low improvement | Medium |
| **P1** | Render-Thread COM/Win32 Blocking (`sessions`, `fullscreen`) | `CoCreateInstance` + `OpenProcess` every 300–350 ms on the 60 FPS render thread | Eliminates periodic render-thread frame-time spikes & redundant OS syscalls | Low |
| **P1** | Multi-Monitor GPU Batching (`wgpu_engine`) | 1 `CommandEncoder` + 1 `queue.submit()` per monitor; per-frame `String` alloc & uniform upload | Lower DX12 submission overhead; eliminates staggered multi-monitor VSync halving | Low–Medium |
| **P1** | WGSL Shaders & Render Scale (`shaders.rs`) | 32 `sin()` hashes/pixel in Aurora at full 4K; per-pixel recomputation of uniform invariants | **40–75% lower GPU shader power** on 1440p/4K displays | Low–Medium |
| **P1** | Release Profile & Crate Split (`Cargo.toml`) | No `[profile.release]` LTO/strip; `vesper-daemon` links `reqwest`/`native-tls`/`self_update` | **10–25% faster hot loops**, **30–50% smaller binaries**, lower daemon RSS | Low |
| **P2** | `vesper-ui` Rendering & Memory (`icons`, `thumbs`, `app`) | Uncached `canvas` icons (40–80+/frame); unbounded RGBA thumbnail map; full-size disk cache | Smooth scrolling/hover, **caps 100+ MB VRAM/RAM growth**, 10× faster thumb reload | Low–Medium |
| **P2** | Audio FFT & Palette Extraction (`fft.rs`, `wcag.rs`, `dwm.rs`) | Recomputed `exp()` LUT + per-bin `sqrt()`, 80 KB/call heap allocs, 1.5 s `WM_SETTINGCHANGE` spam | Lower audio CPU; eliminates Explorer/taskbar repaint stutters during DWM sync | Low |
| **P2** | IPC & Async I/O (`ipc_server`, `ipc_client`, `catalog`) | New Named Pipe per request; 2 Tokio runtimes in daemon; sync `std::fs` inside async code | Fewer daemon threads (-2 OS threads), faster UI status sync, zero render stalls on image load | Low–Medium |

---

## 2. Current vs. Optimized Data & Wakeup Architecture

```mermaid
flowchart TB
    subgraph Current["Current Hot Paths (Bottlenecks)"]
        MF1["Media Foundation D3D11VA\n(1 ID3D11Device per video)"] -->|"TransferVideoFrame"| RT1["D3D11 RT Texture"]
        RT1 -->|"CopyResource + Map() STALL\n(2 GB/s PCIe readback @ 4K60)"| CPU1["Vec<u8> row memcpy\n(2 GB/s CPU copy)"]
        CPU1 -->|"queue.write_texture\n(2 GB/s PCIe upload)"| DX12_1["wgpu DX12 Texture"]
        DX12_1 -->|"Re-drawn at 60 FPS even on\nduplicate video/static image"| PRES1["Per-Monitor Submit & Present"]

        POLL1["83 Hz WebView2 sleep\n+ 62 Hz WASAPI sleep\n+ 3 Hz COM CoCreateInstance\n+ 3 Hz OpenProcess"] -->|"Stalls & wakes CPU"| MAIN1["Daemon Render Thread"]
    end

    subgraph Optimized["Target Optimized Architecture"]
        MF2["Media Foundation D3D11VA\n(Shared ID3D11Device)"] -->|"TransferVideoFrame"| SHARED["DXGI Shared NT Handle\n(Zero-Copy GPU Surface)"]
        SHARED -->|"Sample directly in DX12\n(0 PCIe copies, 0 Map stalls)"| DX12_2["wgpu DX12 Pipeline"]
        DX12_2 -->|"Dirty-flag draw only on\nnew PTS / shader / resize"| PRES2["Single Batched Submit"]

        EVT["Event-Driven Wakeups\n(MsgWaitForMultipleObjects +\nWASAPI Event + Lazy WebView2)"] -->|"~0 Hz idle wakeups"| MAIN2["Daemon Render Thread"]
    end
```

---

## 3. Detailed Bottleneck Analysis

### 3.1 Video Pipeline: GPU → CPU → GPU Round-Trip & Per-Stream D3D11 Devices (P0)

**Locations:**
- `crates/vesper-render/src/video_mf.rs:136-151` (`MfVideoPlayer::open`)
- `crates/vesper-render/src/video_mf.rs:302-335` (`MfVideoPlayer::poll_frame`)
- `crates/vesper-render/src/wgpu_engine.rs:944-962` (`WgpuShaderBackend::poll_video_streams`)

**Root Cause:**
1. Every decoded video frame is blitted on the GPU via `TransferVideoFrame()` to `pool.rt_texture`, copied to a CPU-readable `D3D11_USAGE_STAGING` texture (`CopyResource`), **synchronously mapped** (`Map(..., D3D11_MAP_READ, ...)`—stalling the CPU until the D3D11 queue drains), copied row-by-row into `self.frame_buffer: Vec<u8>`, and then re-uploaded across PCIe via `wgpu::Queue::write_texture()`.
2. Each `MfVideoPlayer` creates its own independent `ID3D11Device` and `IMFDXGIDeviceManager` instead of sharing one across streams.

**Quantitative Cost (4K 3840×2160 BGRA8 @ 60 FPS):**
- Frame size: `3840 × 2160 × 4 = 33.18 MB`.
- Traffic per second: `~1.99 GB/s` GPU→CPU readback + `~1.99 GB/s` CPU row memcpy + `~1.99 GB/s` CPU→GPU upload = **~5.97 GB/s** total memory/PCIe bandwidth, plus 60 synchronous GPU pipeline stalls/sec.
- Resident buffers per 4K stream: `rt_texture` (33 MB) + `staging_texture` (33 MB) + `frame_buffer` (33 MB) + `wgpu::Texture` (33 MB) = **~132 MB**.

**Optimization Strategy:**
- **Step 1 (Quick Win — Eliminate `frame_buffer` & `Map()` Stall):**
  - Pass `mapped.pData` directly to `queue.write_texture()` with `bytes_per_row: Some(mapped.RowPitch)` (padded rows are natively supported by `wgpu::TexelCopyBufferLayout`), deleting `self.frame_buffer` completely (**saves 33 MB RAM and ~2 GB/s memcpy at 4K60**).
  - Double-buffer `staging_texture` (`staging[0]`, `staging[1]`) so frame `N` maps staging `N-1` while copying `rt_texture` into staging `N` (eliminates synchronous GPU pipeline stalls at the cost of 1 frame of latency).
  - Share a single `ID3D11Device` / `ID3D11DeviceContext` across all `MfVideoPlayer` instances.
- **Step 2 (Full Fix — Zero-Copy DXGI Shared Texture Interop):**
  - Allocate `pool.rt_texture` with `D3D11_RESOURCE_MISC_SHARED_NTHANDLE` + `D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX` (or `ID3D11Fence` / `ID3D12Fence`).
  - Import the shared NT handle into `wgpu`'s underlying DX12 device (`wgpu::Device::as_hal::<wgpu::hal::api::Dx12, ...>()` → `ID3D12Device::OpenSharedHandle` → `Device::create_texture_from_hal`).
  - For WCAG palette extraction every 1.5 s, downsample the video texture to a tiny `64×36` (9 KB) render target on the GPU before reading back, instead of mapping a 33 MB full-res frame.

---

### 3.2 Redundant 60 FPS Rendering of Static Images, Duplicate Video Frames, & WebView2 (P0)

**Locations:**
- `crates/vesper-render/src/wgpu_engine.rs:1064-1253` (`WgpuShaderBackend::render_frame`)
- `crates/vesper-daemon/src/main.rs:517-571` (main render loop)

**Root Cause:**
1. **`WallpaperSource::Image`**: Even though an image never animates, `render_frame()` acquires the swapchain, uploads uniforms, executes a fullscreen fragment pass, submits to DX12, and presents **60 times per second indefinitely**.
2. **`WallpaperSource::Video`**: When playing a 24 FPS or 30 FPS video with `target_fps = 60` (or `144`), `poll_video_streams()` returns `0` new frames on 50%–83% of ticks, yet `render_frame()` still re-encodes and re-presents the identical texture every tick.
3. **`WallpaperSource::Web`**: Even when all monitors display WebView2 (which renders via its own DirectComposition pipeline), the daemon loop continues spinning at 60 Hz (`GetCursorPos`, `audio_loopback.snapshot`, `sleep(16ms)`).

**Optimization Strategy:**
- Add `dirty: bool` (and `presented_buffers: u8` to populate swapchain backbuffers initially) on `MonitorSurface`, and `frame_generation: u64` on `SharedVideoStream` (paired with `last_presented_video_gen: u64` per surface).
- Render & present a surface **only** when:
  - Source is `Shader` (animated every frame), OR
  - Source is `Video` and `stream.frame_generation != ms.last_presented_video_gen` (or `ms.dirty`), OR
  - Source is `Image` and `ms.dirty` (initial configure, resize, source switch, or `SurfaceError::Lost`/`Outdated`).
- When no surface is an active `Shader` or `Video` (all `Image` or `Web`), drop the daemon loop out of 60 Hz pacing into event-driven waiting (0% daemon GPU usage, ~0% CPU usage).

---

### 3.3 Continuous Background Polling & Timer Wakeups (P0)

**Locations:**
- `crates/vesper-render/src/webview.rs:112, 191-279` (`WebView2Manager::start`, `run_sta_loop`)
- `crates/vesper-audio/src/loopback.rs:88-242` (`run_loopback_thread`, `capture_session`)
- `crates/vesper-daemon/src/main.rs:518-525, 566-571` (paused sleep & frame pacing)

**Root Cause:**
1. **WebView2 STA Thread (`webview.rs:191-279`):** Spawned unconditionally on daemon startup (`wgpu_engine.rs:313`) even when no WebView2 wallpaper is ever used, and polls `PeekMessageW` + `rx.try_recv()` with `thread::sleep(Duration::from_millis(12))` → **~83 wakeups/second permanently**.
2. **WASAPI Loopback Thread (`loopback.rs:103-237`):**
   - Runs at **~62 Hz** (`sleep(16ms)`) even when the daemon is **paused** (e.g., during fullscreen games or display off) or when **no audio-reactive shader is active**.
   - When disabled (`enabled == false`), still wakes every **120 ms** (`loopback.rs:110`) to acquire `RwLock::write()`.
   - Calls `analyzer.push_samples()` **inside the inner packet-drain loop** (`loopback.rs:191-226`), running multiple 512-point FFTs per wake when >1 packet queued and discarding intermediate outputs.
3. **Daemon Paused Loop (`main.rs:518-525`):** Sleeps in a **50 ms** polling loop (20 Hz) while paused instead of blocking on Win32 messages + IPC wakeup event.
4. **Windows Timer Resolution (`main.rs:569-571`):** `std::thread::sleep(frame_budget - spent)` uses Windows' default 15.6 ms system clock granularity, causing frame-pacing jitter and undershooting 60 FPS (or double-waiting after `PresentMode::Fifo` VSync already blocked!).

**Optimization Strategy:**
- **Lazy-spawn `WebView2Manager`** on the first `WallpaperSource::Web` attachment; replace `PeekMessageW + sleep(12ms)` with blocking **`MsgWaitForMultipleObjectsEx`** woken by a Win32 manual-reset/auto-reset `HANDLE` Event signaled whenever `WebCmd` is enqueued (**83 Hz → 0 Hz idle wakeups**).
- **Auto-suspend WASAPI loopback** whenever the daemon is paused OR no active surface uses a `Shader` source; park the thread on a `Condvar` (0 Hz when inactive). When active, switch to WASAPI **`AUDCLNT_STREAMFLAGS_EVENTCALLBACK`** (`WaitForMultipleObjects` on audio ready event + wake event) and drain all queued WASAPI packets into `mono_buf` before running **a single FFT** per wake.
- **Event-driven daemon pause:** Signal a Win32 Event from `ipc_server.rs` when pushing an `IpcCommand`; when paused (or all-static/WebView2), sleep in `MsgWaitForMultipleObjectsEx(&[ipc_event], next_watcher_timeout_ms, QS_ALLINPUT)` so IPC commands and Win32 events (`WM_WTSSESSION_CHANGE`, `WM_POWERBROADCAST`) wake the daemon in **<1 ms** with **0 extraneous wakeups**.
- **Fix active frame pacing:** Let `PresentMode::Fifo` pace the primary 60 Hz path when `effective_fps` matches display refresh, or use Windows high-resolution waitable timers (`CreateWaitableTimerExW` with `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`) for exact sub-millisecond frame pacing without global `timeBeginPeriod(1)` power penalties.

---

### 3.4 Blocking COM/Win32 Syscalls on the Daemon Render Thread (P1)

**Locations:**
- `crates/vesper-audio/src/sessions.rs:27-89` (`detect_external_audible_session`)
- `crates/vesper-watcher/src/fullscreen.rs:63-132` (`detect_fullscreen`)
- `crates/vesper-watcher/src/lib.rs:143-152` (`Win32Watcher::poll_if_due`)
- `crates/vesper-daemon/src/main.rs:145-173, 437-466`

**Root Cause:**
1. **Audio Session COM Churn (`sessions.rs:31-46`, `main.rs:444-466`):** Every 350 ms on the main render thread, `detect_external_audible_session()` calls `CoCreateInstance(&MMDeviceEnumerator)` → `GetDefaultAudioEndpoint` → `Activate::<IAudioSessionManager2>()` → `GetSessionEnumerator()` → `OpenProcess` + `QueryFullProcessImageNameW`. This runs even when `state.muted == true` or no Video/Web wallpaper with audio is playing!
2. **Fullscreen Check Ordering (`fullscreen.rs:102-121`):** On every 300 ms tick on the main render thread, `detect_fullscreen()` calls `DwmGetWindowAttribute(DWMWA_CLOAKED)`, `GetClassNameW` (heap `String`), and **`OpenProcess` + `QueryFullProcessImageNameW` + `CloseHandle` (heap `String`)** *before* checking whether the window rectangle actually covers the monitor (`rect_covers_monitor`). For ~95% of desktop usage (non-fullscreen foreground window), all of those syscalls and allocations are wasted!
3. **Redundant Power Polling (`vesper-watcher/src/lib.rs:150`):** Calls `query_power_status()` every 300 ms even though `DesktopHost` already delivers `HostEvent::PowerStatusChanged` on `WM_POWERBROADCAST`.
4. **Per-Frame Cursor Bounds Loop (`main.rs:145-173`):** `normalized_desktop_cursor()` iterates `state.monitors` **4 separate times every frame** to recompute `(min_x, min_y, max_x, max_y)`, and calls `GetCursorPos` even when no shader is active.

**Optimization Strategy:**
- **Reorder `detect_fullscreen()`:** Check `GetForegroundWindow()` → `IsWindowVisible`/`IsIconic` → `get_visible_window_rect` + `get_monitor_info_for_window` → `rect_covers_monitor` **first**. Only run `is_window_cloaked`, `get_class_name`, and `query_process_basename` when a window actually covers the monitor bounds. Cache `(last_pid, exe_basename)` for a bounded LRU/1-entry cache.
- **Skip `detect_external_audible_session()`** whenever paused, manually muted (`state.muted`), or when no active surface has unmuted Video/Web audio. Cache `IMMDeviceEnumerator` + `IAudioSessionManager2` across polls (refresh on error / device change) and move the poll off the render thread onto a lightweight helper thread or reuse the audio thread.
- **Throttle `query_power_status()`** to event-driven (`WM_POWERBROADCAST`) + 15 s safety fallback.
- **Precompute `virtual_desktop_bounds`** once in `DaemonState::sync_monitors()`, and skip `GetCursorPos()` when no monitor renders a `Shader`.

---

### 3.5 Multi-Monitor GPU Submission Batching & Zero-Alloc Frame Loop (P1)

**Locations:**
- `crates/vesper-render/src/wgpu_engine.rs:508-533, 1082-1246`

**Root Cause:**
1. `render_frame()` allocates a new `CommandEncoder` and calls `self.queue.submit()` **once per monitor** inside the surface loop (`wgpu_engine.rs:1111, 1243`).
2. Every shader surface executes `self.shader_pipelines.get(&(id.clone(), ms.config.format))` (`wgpu_engine.rs:1135`), allocating a `String` on the heap 60 times/sec per monitor.
3. `VideoQuadUniforms` is re-uploaded via `queue.write_buffer()` on every frame (`wgpu_engine.rs:1172, 1214`) even though `surface_size`, `video_size`, and `fit_mode` are static between resizes/source changes.
4. Presenting multiple `PresentMode::Fifo` swapchains sequentially inside one loop can stall on staggered VBlanks across heterogeneous monitors (e.g., 60 Hz + 144 Hz), dropping effective FPS.

**Optimization Strategy:**
- Acquire all dirty `SurfaceTexture`s, encode all monitor render passes into a **single `CommandEncoder`**, call **`self.queue.submit(std::iter::once(encoder.finish()))` once**, then call `frame.present()` on all acquired frames.
- Cache the pipeline key or store an `Arc<wgpu::RenderPipeline>` (or use a lookup wrapper supporting `Borrow` without cloning `String`) directly on `MonitorSurface` when `set_source()` / `configure_surface()` runs → **zero `HashMap` lookups and zero heap allocations per frame**.
- Cache `last_video_uniforms: Option<VideoQuadUniforms>` on `MonitorSurface` and only call `queue.write_buffer()` on change.
- For multi-monitor setups with mismatched refresh rates, allow `PresentMode::Mailbox` or `AutoNoVsync` when pacing via high-res waitable timer, or present secondary monitors without blocking the primary swapchain.

---

### 3.6 WGSL Shader ALU Optimization & Configurable Render Scale (P1)

**Locations:**
- `crates/vesper-render/src/shaders.rs:100-109, 132-351`

**Root Cause:**
1. **`AURORA_FRAGMENT` (`shaders.rs:133-198`):** Runs two 4-octave `fbm()` calls per pixel = 8 `noise()` = **32 `hash21()` calls**, each invoking transcendental `sin(h)` (`fract(sin(h) * 43758.5453123)`), plus `pow(col, vec3(0.95))` (3 `exp2`/`log2` ops). At 4K 60 FPS (~500M pixels/sec), this is **~16 billion `sin()` ops/sec** on integrated GPUs!
2. **`WAVES_FRAGMENT` (`shaders.rs:216-235`):** Recomputes pixel-invariant `ribbon_col`, `amp`, `freq`, `speed`, `y_offset`, and `sample_band()` for all 5 ribbons on every pixel; `sample_band()` uses branching `if` chains on every call.
3. **Full Native Resolution Rendering:** Smooth atmospheric shaders (`aurora`, `waves`, `dusk`) render at 100% native 4K/1440p pixel count despite containing mostly low-frequency gradients.

**Optimization Strategy:**
- Replace `sin()`-based `hash21` in `AURORA_FRAGMENT` with a fast transcendental-free ALU hash (e.g., Dave Hoskins' `p3 = fract(vec3(p.xyx) * 0.1031); p3 += dot(p3, p3.yzx + 33.33); return fract((p3.x + p3.y) * p3.z);`) — **40–60% lower GPU ALU load** and cleaner precision across Intel/AMD/NVIDIA iGPUs.
- Remove or linearize `pow(col, vec3(0.95))` at `shaders.rs:197` (negligible visual difference, saves 3 transcendentals/pixel).
- Replace `sample_band()` `if`-ladder with a branchless `u.bands[idx >> 2u][idx & 3u]` (valid in WGSL) or pre-pack wave parameters into uniforms.
- Add an optional `shader_render_scale` setting (e.g., `0.5`–`1.0`, defaulting to `0.75` on >1440p displays or on battery): render shaders to a smaller offscreen `Rgba8Unorm`/`Bgra8UnormSrgb` texture and linearly upscale with the existing quad pipeline (**44–75% fewer fragment invocations**).

---

### 3.7 Audio FFT & WCAG Palette / DWM Sync Optimizations (P2)

**Locations:**
- `crates/vesper-audio/src/fft.rs:72-141` (`SpectrumAnalyzer::push_samples`)
- `crates/vesper-audio/src/loopback.rs:28, 281-306` (`RwLock<AudioSpectrum>`, `decode_to_mono`)
- `crates/vesper-theme/src/wcag.rs:86-146` (`extract_dominant_accent_bgra`)
- `crates/vesper-theme/src/dwm.rs:60-92` (`DwmThemeSync::apply_accent`)
- `crates/vesper-daemon/src/main.rs:214-218` (`update_active_palette`)

**Root Cause:**
1. **FFT (`fft.rs:99-123`):**
   - Computes 32 `f32::exp()` calls to derive `b0..b1` band indices on every single audio push instead of caching a `[ (usize, usize); 16 ]` table per `sample_rate_hz`.
   - Calls `bin.norm()` (`sqrt`) on every FFT bin inside the inner loop (~255 `sqrt` calls/FFT) instead of taking max squared magnitude `re*re + im*im` and a single `sqrt()` per band (16 `sqrt` calls/FFT).
   - Uses a complex-to-complex 512-point FFT on purely real audio input instead of real-to-complex (`realfft`), doing ~2× the necessary math.
   - Uses `% FFT_SIZE` inside tight loops and `Arc<RwLock<AudioSpectrum>>` instead of power-of-2 bitmasking + lock-free atomic/seqlock publishing.
   - `decode_to_mono()` lacks a specialized stereo (`ch == 2`) fast path for SIMD auto-vectorization.
2. **Palette Extraction (`wcag.rs:93-97`):** Allocates **5 × 4096 × `f32` = 80 KB on the heap** every 1.5 s during video playback, zeroes all 80 KB, and scans all 4096 bins even though at most 2048 pixels are sampled.
3. **Duplicate WCAG Calculation (`main.rs:214-218`):** `update_active_palette()` calls `build_palette_info()` twice back-to-back.
4. **DWM Broadcast Storm (`dwm.rs:64-85`):** During video playback, `extract_dominant_accent_bgra()` runs every 1.5 s; any ±1 RGB channel drift writes the registry and broadcasts `WM_SETTINGCHANGE("ImmersiveColorSet")` to **every window in Windows**, forcing Explorer, Taskbar, and apps to re-layout and repaint every 1.5 seconds!

**Optimization Strategy:**
- Precompute `(b0, b1)` band bin edges when `sample_rate_hz` changes; track `peak_norm_sq` and apply `sqrt()` once per band; switch to `realfft` (~2× faster FFT); specialize `ch == 2` in `decode_to_mono()`; replace `RwLock` with a lock-free triple-buffer / `SeqLock`.
- Quantize `extract_dominant_accent_bgra()` to 3-bit-per-channel (`8×8×8 = 512` bins, stack-allocated `[AccentBin; 512]` ≈ 8 KB, zero heap allocations) or reuse a persistent scratch buffer.
- Deduplicate `build_palette_info()` in `update_active_palette()`.
- Add a **perceptual color delta threshold** (e.g., squared RGB distance `< 400`, ~20 units per channel) + minimum 4–5 s cooldown in `DwmThemeSync::apply_accent()` before modifying the registry and broadcasting `WM_SETTINGCHANGE`.

---

### 3.8 `vesper-ui` Rendering, Memory Growth, & IPC Overhead (P2)

**Locations:**
- `crates/vesper-ui/src/widgets/icons.rs:36-102` (`icon`, `VectorIcon`)
- `crates/vesper-ui/src/app.rs:147-151, 350, 535-544, 955, 1024, 1183, 1220`
- `crates/vesper-ui/src/thumbs.rs:42-105`
- `crates/vesper-ui/src/library.rs:302-335`
- `crates/vesper-ui/src/ipc_client.rs:13-60`
- `crates/vesper-daemon/src/ipc_server.rs:34-37` & `crates/vesper-daemon/src/main.rs:175-193`

**Root Cause:**
1. **Uncached Canvas Vector Icons (`icons.rs:36-102`):** Every icon widget creates a fresh `canvas` with `Frame::new()` and **no `canvas::Cache`**, re-tessellating Lyon geometry for 40–80+ icons on every single UI repaint (scroll, hover, keystroke, 3 s telemetry tick).
2. **Unbounded Thumbnail Memory & Full-Size Disk Cache (`app.rs:147-150`, `thumbs.rs:73-80`):**
   - `catalog_thumbs` grows indefinitely across Discover searches and pagination (`440×248×4 = 436 KB` CPU + GPU texture per entry; 200 entries = **~87 MB RAM + ~87 MB VRAM**), and is never cleared when hiding the window to the system tray.
   - `fetch_remote_thumbnail()` writes the **full uncompressed/original downloaded image** (up to 12 MB) to disk and re-decodes/resizes the full UHD image on every restart instead of saving the already-resized `440×248` thumbnail (~15–30 KB).
3. **Repeated `reqwest::Client` Construction (`app.rs:244, 350, 955, 1024, 1067, 1129`):** Every catalog query, thumbnail batch, download, and update check constructs a new `CatalogClient`/`UpdateClient`, throwing away TLS sessions and HTTP/2 connection pools.
4. **HUD Cache Invalidation & Search Allocations (`app.rs:1220, 1227`, `library.rs:324-326`):** Arrow-key navigation in the HUD clears *all* `hud_preview_caches`; `LocalLibrary::filtered()` allocates 3 lowercase `String`s per item on every render.
5. **Named Pipe Reconnect Per Poll & Duplicate Tokio Runtimes (`ipc_client.rs`, `ipc_server.rs`, `main.rs:175-193`):**
   - `vesper-ui` opens and closes a new Named Pipe handle + 8 KB `BufReader` on every 3 s status poll and command.
   - `vesper-daemon` creates a 2-worker multi-threaded Tokio runtime for `ipc_server` **plus** a second `current_thread` Tokio runtime solely for `tokio::signal::ctrl_c()`.

**Optimization Strategy:**
- Convert the 16 static `IconKind` shapes to embedded SVGs (`iced::widget::svg` via `svg::Handle::from_memory`—cached internally by `iced_wgpu`) or a shared icon cache, eliminating 40–80+ per-frame `canvas` tessellations.
- Cap `catalog_thumbs` with an LRU cache (e.g., 64–96 entries) and drop `catalog_thumbs` (and clear `card_preview_caches`) when closing the main window to the system tray.
- Save the **already-resized `440×248` JPEG/WebP** to `%LOCALAPPDATA%\vesper-engine\cache\thumbs\` (10–50× smaller on disk, ~10× faster cache hits) with a 50 MB LRU disk cap.
- Store one shared `CatalogClient` and `UpdateClient` on `VesperApp`.
- Move HUD selection highlight from inside `PreviewBanner` canvas to the outer `container` border so `hud_preview_caches` never clears on arrow-key navigation; avoid per-item `to_ascii_lowercase()` allocations (pre-store lowercase search key or use ASCII case-insensitive substring search).
- Consolidate `vesper-daemon` IPC + `ctrl_c` into a **single `current_thread` Tokio runtime** (-2 OS threads, lower memory); keep a persistent Named Pipe client in `vesper-ui` with transparent reconnect.

---

### 3.9 Blocking I/O in Async & Render Paths (`vesper-catalog`, `vesper-render`, `vesper-daemon`) (P2)

**Locations:**
- `crates/vesper-render/src/wgpu_engine.rs:834-894` (`ensure_image_texture`)
- `crates/vesper-daemon/src/state.rs:109-124` (`PersistentConfig::save`)
- `crates/vesper-catalog/src/catalog.rs:235-250, 431-500` (`fetch_denvercoder1`, `download_to_package`)

**Root Cause:**
1. `ensure_image_texture()` decodes PNG/JPEG/WebP synchronously on the daemon's main render thread (100–400 ms freeze for 4K PNGs) and performs a manual CPU `RGBA → BGRA` byte-swap loop (`wgpu_engine.rs:849-851`).
2. `PersistentConfig::save()` performs synchronous TOML serialization and `fs::write()` on the daemon's main render thread on every IPC mutation (`SetFps`, `SetVolume`, `Apply*`).
3. `download_to_package()` runs synchronous, unbuffered `std::fs::File::write_all()` inside an `async fn` (blocking Tokio worker threads and issuing a write syscall per network chunk).
4. `fetch_denvercoder1()` re-downloads and parses the entire GitHub `images.json` on every page turn and search keystroke.

**Optimization Strategy:**
- Upload decoded images directly as **`wgpu::TextureFormat::Rgba8UnormSrgb`** (zero CPU pixel swizzle—compatible with the existing `video_texture_bgl` float-sampled layout!) and offload `image::open()` to a background worker thread with a completion channel.
- Offload `PersistentConfig::save()` to a debounced background saver thread using atomic write-to-temp + rename.
- Use `tokio::io::BufWriter` (64 KB buffer) over `tokio::fs::File` in `download_to_package()`.
- Cache `DenverCoder1` parsed JSON inside `CatalogClient` with a 15-minute TTL (`Arc<RwLock<Option<(Instant, Vec<DenverCoderItem>)>>>`).

---

### 3.10 Build Configuration, Binary Size, & Dependency Graph (P1)

**Locations:**
- `Cargo.toml` (root workspace)
- `crates/vesper-daemon/Cargo.toml:17, 22`
- `crates/vesper-catalog/Cargo.toml`

**Root Cause:**
1. **No `[profile.release]` configuration in `Cargo.toml`:** Release binaries currently build with `lto = false`, `codegen-units = 16`, `strip = "none"`, and `panic = "unwind"`. Cross-crate inlining across `vesper-audio`, `vesper-render`, `vesper-theme`, and `vesper-daemon` is disabled.
2. **`vesper-daemon` pulls in HTTP/TLS/Updater stack:** `crates/vesper-daemon/Cargo.toml:22` depends on `vesper-catalog` solely for `load_package_dir()` (`state.rs:352`), which pulls `reqwest`, `native-tls`, `self_update`, `zip`, and `sha2` into the always-resident background daemon binary.
3. **`tokio = { version = "1.53", features = ["full"] }` (`Cargo.toml:49`):** Enables unused Tokio subsystems across all binaries.
4. **Dual `wgpu` Versions in Workspace:** `iced 0.13` bundles `wgpu 0.19` while `vesper-render` uses `wgpu 24.0`, nearly doubling clean workspace compile times (future upgrade to `iced 0.14+` will unify `wgpu` versions).

**Optimization Strategy:**
- Add tuned release profile to root `Cargo.toml`:
  ```toml
  [profile.release]
  opt-level = 3
  lto = "thin"          # or "fat" for release CI builds
  codegen-units = 1
  strip = "symbols"
  panic = "abort"
  ```
- Gate `vesper-catalog`'s HTTP/updater dependencies behind Cargo features (`default = ["network", "updater"]`) so `vesper-daemon` depends on `vesper-catalog = { workspace = true, default-features = false }` (manifest loading only).
- Narrow `tokio` features per crate (e.g., `vesper-daemon`: `["rt", "net", "io-util", "sync", "signal"]`; `vesper-ui`: `["rt-multi-thread", "net", "io-util", "sync", "time", "fs"]`).

---

## 4. Phased Implementation Roadmap

### Phase 1: High-Impact Quick Wins (Low Risk, Immediate Measurable Gains)
1. **Build Profile & Feature Trimming (`Cargo.toml`, `vesper-catalog`, `vesper-daemon`):**
   - Add `[profile.release]` (`lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`, `panic = "abort"`).
   - Feature-gate `vesper-catalog` so `vesper-daemon` drops `reqwest`/`native-tls`/`self_update`/`zip`.
   - Narrow `tokio` features across crates.
2. **Dirty-Driven Rendering (`wgpu_engine.rs`, `vesper-daemon/src/main.rs`):**
   - Skip presenting `Image` surfaces when unchanged and `Video` surfaces when `pts` hasn't advanced.
   - Skip `VideoQuadUniforms` `write_buffer` when unchanged; upload `Image` directly as `Rgba8UnormSrgb` (remove CPU BGRA swap).
   - Batch all monitors into one `CommandEncoder` + one `queue.submit()`, and eliminate per-frame `String` clone on shader pipeline lookup.
3. **Render-Thread Syscall & Allocation Cleanup (`fullscreen.rs`, `sessions.rs`, `wcag.rs`, `dwm.rs`, `main.rs`):**
   - Reorder `detect_fullscreen()` so `rect_covers_monitor()` runs before `OpenProcess`/`GetClassNameW`/`DWMWA_CLOAKED`.
   - Skip `detect_external_audible_session()` when muted/paused/silent; cache COM `IAudioSessionManager2`.
   - Precompute virtual desktop cursor bounds; deduplicate `build_palette_info()`; add ΔRGB + cooldown guard to `DwmThemeSync::apply_accent()`.
   - Replace 80 KB heap allocations in `extract_dominant_accent_bgra()` with stack/reused 512-bin quantization.
4. **Video Staging Quick Win (`video_mf.rs`, `wgpu_engine.rs`):**
   - Upload directly from `mapped.pData` with `RowPitch` (delete `frame_buffer`), double-buffer `staging_texture`, and share one `ID3D11Device` across video streams.

### Phase 2: Event-Driven Zero-Wakeup Architecture & Audio/Shader Tuning
1. **Eliminate Polling Wakeups:**
   - Lazy-start `WebView2Manager` and replace `sleep(12ms)` with `MsgWaitForMultipleObjectsEx` + wakeup Event.
   - Suspend WASAPI loopback when paused or no shader is active; switch to `AUDCLNT_STREAMFLAGS_EVENTCALLBACK`; run one FFT per wake after draining packets; park on `Condvar` when idle.
   - Replace daemon paused `sleep(50ms)` with `MsgWaitForMultipleObjectsEx` woken by IPC command Event; replace active `thread::sleep` with high-resolution waitable timer (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`).
   - Collapse `vesper-daemon`'s two Tokio runtimes into a single `current_thread` runtime.
2. **Audio FFT & WGSL Shaders:**
   - Cache FFT logarithmic band bin ranges; compute `peak_norm_sq` with one `sqrt()` per band; migrate to `realfft`; specialize stereo downmix; use lock-free spectrum snapshot.
   - Replace `sin()`-based `hash21` in `vesper-aurora` with ALU hash; lift uniform invariants in `vesper-waves`; add configurable `shader_render_scale`.

### Phase 3: Zero-Copy GPU Video Interop & `vesper-ui` Polish
1. **Zero-Copy D3D11VA → DX12 Video Interop (`video_mf.rs`, `wgpu_engine.rs`):**
   - Create shared NT-handle D3D11 render target + keyed mutex/fence and import into `wgpu` DX12 via `hal` (fallback cleanly to Phase 1 double-buffered staging if adapter/Vulkan doesn't support DX12 shared handles).
   - GPU-downsample to `64×36` for 1.5 s palette extraction.
2. **`vesper-ui` & Catalog Efficiency:**
   - Replace uncached `canvas` icons in `widgets/icons.rs` with cached embedded SVGs (`iced::widget::svg`).
   - Add LRU eviction to `catalog_thumbs`, clear caches on hide-to-tray, and store resized `440×248` thumbnails on disk with a size cap.
   - Share one `CatalogClient` + persistent Named Pipe client across `VesperApp`; decouple HUD selection styling from `canvas::Cache`.
   - Use `tokio::fs` + `BufWriter` in `download_to_package()`, cache `DenverCoder1` JSON with TTL, and offload daemon image decoding & `config.toml` persistence to background tasks.

---

## 5. Verification & Benchmarking Protocol

Measure each phase against a reproducible baseline on Windows 10/11 (`cargo build --workspace --release`):

| Metric | Measurement Tool / Method | Target After All Phases |
| :--- | :--- | :--- |
| **4K60 Video Playback (CPU / GPU / RAM)** | Task Manager + Process Explorer + GPU-Z (3D & Video Decode % + PCIe Bus) | CPU < 1.5%, 3D GPU < 3%, zero `Map()` stalls, -65–100 MB RAM/VRAM |
| **Static Image / WebView2 Daemon Load** | Task Manager / Windows Performance Recorder (WPR) | **0% daemon GPU**, < 0.1% daemon CPU, < 1 wakeup/sec |
| **Paused / Fullscreen Game Overhead** | WPR / ETW CPU Sampling & Context Switch trace | **0 GPU submissions**, < 0.05% CPU, ~0–3 wakeups/sec |
| **4K60 `vesper-aurora` Shader GPU Load** | GPU-Z / PresentMon frame time (ms) | **40–70% reduction** in GPU shader time & power draw |
| **UI Discover Browsing Memory (10 pages)** | Process Explorer Private Bytes + GPU Dedicated Memory | Bounded < 40 MB thumbnail cache; drops when hidden to tray |
| **Release Binary Sizes** | `Get-Item target\release\vesper-*.exe \| Select Name, Length` | **30–50% smaller** (`vesper-daemon.exe` significantly leaner) |
| **Correctness & Regression Suite** | `cargo test --workspace` + visual check across all 4 backends & multi-monitor DPI | 100% existing + new unit/integration tests pass |
