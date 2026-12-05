# Vesper Engine plan review

**Verdict — ready for a focused Windows prototype.** The full roadmap still needs decisions and acceptance criteria before implementation. The workspace is a single Cargo package with an empty dependency list and a Hello World entry point. The first engineering question is whether Vesper can host and recover an animated surface behind the desktop icons on its target Windows builds. Phase 1 currently makes that experiment compete with IPC, multi-monitor rendering, and a 60 FPS target.

## Prioritized findings

| ID | Priority | Plan lines | Revision |
| --- | --- | --- | --- |
| B1 | Blocker | 35–39, 58–59, 71–79 | **Make desktop hosting a compatibility experiment.** Name the Windows builds to test. Validate the discovered Explorer topology and effective DPI at runtime. Define clean teardown, bounded reacquisition after Explorer restarts, and fallback to the desktop’s current wallpaper. Microsoft documents style and DPI effects of cross-process window parenting. Lively’s release notes provide a precedent for version-specific compatibility work. [SetParent](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setparent) · [Lively release notes](https://github.com/lively-community/lively/releases?after=v1.2.0.4) |
| B2 | Blocker | 7–11, 19, 37–39, 61–72, 79–83 | **Make low impact observable.** Replace “zero,” “immediate,” and “all VRAM” with measured targets for detection, quiescence, allocations, resume, and game frame times. Define distinct pause and resource release behavior. Keep pause reasons independent so closing a fullscreen app cannot undo manual pause or an active lock. Treat fullscreen and window coverage as detection signals, with policy for false positives. `QUNS_BUSY` also covers presentation settings, and `GetWindowRect` can be DPI-virtualized and include invisible resize borders. [Notification states](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/ne-shellapi-query_user_notification_state) · [GetWindowRect](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowrect) · [GPUView](https://learn.microsoft.com/en-us/windows-hardware/drivers/display/using-gpuview) |
| B3 | Blocker | 3–19, 23–54, 74–97 | **Define a first release and executable milestones.** Start with one interactive-session process and one display. Specify the planned file and entry-point changes, dependencies, commands, and pass criteria for each milestone. Decide the host/render path for the experiment, followed by the video path for the first release. Use a named spike with a decision criterion for each unresolved dependency. Keep later features as individually scoped roadmap items. |
| M1 | Major | 39, 47–49, 72, 81–83 | **Choose how video reaches the desktop.** Test native window embedding with mpv first. The upstream manual documents Win32 HWND embedding. Compare that path with direct video integration only if the prototype shows a need for custom presentation or shader composition. Before shipping, name the codec/container pairs, verify the active decode path and fallback, pin the shipped build, and confirm runtime and distribution requirements. Treat D3D11-to-wgpu texture import as a separate integration with its own adapter, synchronization, lifetime, and copy costs. [mpv options](https://github.com/mpv-player/mpv/blob/master/DOCS/man/options.rst) · [Media Foundation formats](https://learn.microsoft.com/en-us/windows/win32/medfound/supported-media-formats-in-media-foundation) · [FFmpeg licensing notes](https://www.ffmpeg.org/legal.html) |
| M2 | Major | 12, 21–40, 49–52, 77, 85–91 | **Assign process and thread ownership before adding clients.** Give the resident process ownership of the Win32 message loop and desktop HWNDs. When a separate CLI is introduced, define command targets, protocol version, apply failures, and singleton behavior. Restrict the pipe to the intended interactive user and session. Place WebView2 on an STA thread with a message pump when the web backend is introduced. [Named pipe access rights](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights) · [WebView2 threading](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/threading-model) |
| M3 | Major | 12, 19, 37–39, 59, 71–72, 79, 87 | **Give multi-monitor support an explicit contract.** Define a persisted display identity, coordinate transforms, and behavior on rearrangement, hot-plug, mixed DPI, and adapter changes. State which display a HUD or CLI action targets and when a fullscreen app pauses every output. Share render or decode resources only once independent playback timelines and resource ownership are defined. |
| M4 | Major before distribution | 14, 17, 39, 49, 91, 94–97 | **Define what downloaded content may do.** Treat local media paths, catalog assets, web wallpapers, and application updates as distinct inputs. Before shipping downloads, validate type, size, package paths, and provider rights. Before web wallpapers ship, define desktop-only input behavior, deny native bridges by default, and restrict navigation and permissions. Require verified updates and clean recovery after interrupted installation. [WebView2 security guidance](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/security) |
| M5 | Major before the feature ships | 11, 13, 18, 31, 40, 68–69, 89–92 | **Specify the effects of optional integrations.** Split audio loopback from auto-mute. Define audible external activity, the wallpaper’s own audio, device changes, and restoration. Windows session activity begins when a stream runs, so use an audible-level rule if audibility is the product requirement. Limit the first palette feature to app UI unless system accent changes have a tested API or mechanism, explicit opt-in, and a clear restore policy. Specify which monitor drives a shared accent and what contrast pair is checked. [Audio session states](https://learn.microsoft.com/en-us/windows/win32/api/audiosessiontypes/ne-audiosessiontypes-audiosessionstate) · [DWM colorization API](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/nf-dwmapi-dwmgetcolorizationcolor) |
| N1 | Nit | 14, 27–52, 54, 58–72, 79, 87, 92 | **Tighten terminology and claims.** Use “desktop window hosting” consistently. Mark unverified Windows build behavior, crate performance, and DX12 or texture-transfer choices as hypotheses. Separate palette extraction from contrast checks. Align the component labels and state the interaction target when referring to the active monitor. |


## Proposed first milestones

1. **Desktop-host experiment.** Use a single process, a Win32 window, and a simple animation on one monitor. Record the exact Windows build, Explorer layout, effective DPI, and observed result. Exercise icon selection, Show Desktop, Explorer restart, and shutdown. If the hierarchy cannot be validated, fall back to the static wallpaper Windows already manages and report the reason. Decide which Windows builds to claim after testing.
2. **Local-video slice.** Loop one user-selected, muted H.264 MP4 with one backend. Start with a direct HWND playback spike. Collect evidence of hardware decode, software fallback, and clean teardown on the chosen build and driver. Add manual apply, pause, and resume. Store a local path and use a static fallback when the file disappears or cannot decode.
3. **Automatic pause.** Add fullscreen and lock signals, compose them with manual pause, and emit the reason in diagnostics. Measure a foreground event through the last frame submission and last decode. Verify that leaving fullscreen cannot override a manual pause or an active lock. Add battery handling and multi-monitor behavior after the one-monitor lifecycle passes.

| Acceptance area | Evidence required |
| --- | --- |
| Placement and recovery | Exact OS builds tested. Icons remain visible and clickable, and the wallpaper does not take focus. Explorer restart produces one valid surface or a clear fallback. Shutdown leaves the native wallpaper available. |
| Automatic pause | Test exclusive fullscreen, borderless fullscreen, a maximized window, lock/unlock, and two simultaneous pause reasons. Capture detection-to-quiescence and resume times from repeated runs. Document what happens to each output. |
| Resource use | Capture idle CPU and wakeups, wallpaper presents and decoder activity, GPU allocation/residency where observable, and resume latency. Compare the same repeatable game scene against app closed and app paused. Report frame-time percentiles and variation over repeated runs. Define numerical release thresholds after establishing the baseline, before expanding the graphics scope. |
| Release scope | Distinguish tested Windows 11 builds from Windows 10 compatibility investigation. Prove local playback, fallback, and policy before adding a second renderer or shipping catalog and update capabilities. |


## Candidate decisions for the revised plan

| Decision | Starting choice | Evidence to revisit |
| --- | --- | --- |
| Desktop host | Probe Explorer at runtime and identify a valid attachment before showing the surface. Leave the current native wallpaper visible if attachment fails. | Tested shell layouts, failure and recovery behavior, effective DPI, and icon input on each supported build. |
| Process layout | One per-user interactive instance for the host proof. Introduce Named Pipes when an independent CLI or UI client enters scope. | A concrete lifecycle or isolation requirement for a process boundary. |
| Video path | Direct playback into a Vesper-owned HWND for the first local-video experiment. Evaluate mpv against a platform-native path if packaging, decode behavior, or control requirements justify it. | Hardware decode and fallback, idle and paused resource costs, shutdown, packaging, and development effort. |
| Compatibility | Select a specific Windows 11 development build for the first proof. Assign test cases before making Windows 10 or wider Windows 11 compatibility claims. | Interactive results on each committed build and display setup. Microsoft lists October 14, 2025 as the end of regular servicing for Windows 10 22H2. [Windows client versions](https://learn.microsoft.com/en-us/windows/release-health/supported-versions-windows-client) |


## Traceability

| Revision | Initial zoom out | Comprehension | Critic review | Intermediate zoom out | Implementation readiness |
| --- | --- | --- | --- | --- | --- |
| B1 | Z1 | C4 | D3, D8, S4, Y3 | IZ2 | R3, R8, E3, E6, T1 |
| B2 | Z4, I1–I2 | C1–C2, C10 | D2, D4, Y1 | IZ3 | R3–R4, R8, E3–E4, E6, T1, T3 |
| B3 | Z1–Z3 | C9–C11 | D1–D2, S1–S2 | IZ1, IZ4 | R1–R2, R8, E2, E6, T2 |
| M1 | Z3–Z4, I1 | C10–C11 | D1, D7, S1, Y10 | IZ1, IZ4–IZ5 | R4, E1, E4, T2, T4 |
| M2 | Z2 | C3, C6 | D5, S3–S4, Y7 | IZ2, IZ5 | R2, R5, E2–E4 |
| M3 | Z1, Z4, I1 | C2, C4, C6, C10 | D8, S4, Y5, Y7 | IZ2–IZ3 | R3, R5, R8, E3–E4, E6, T1 |
| M4 | Z3 | C5, C9, C11 | D6, S4, Y8 | IZ4 | R6–R8, E1, E4–E6, T2, T6 |
| M5 | Z3 | C7–C8 | D9–D10, Y4, Y6, Y9 | IZ4 | R6, E4, T3 |
| N1 | Z5 | C6, C12 | Y2–Y10 | IZ5 | T1, T4–T6 |

## Review scope

Five independent review stages covered the whole document. Lines 1–73 served as the design, and the phased roadmap at lines 74–97 served as the basis for the readiness review. Workspace context consisted of `Cargo.toml` and `src/main.rs`. The comprehension reviewer used the plan alone. The linked Aura project was outside the workspace baseline. Public references cited in this report verify API semantics and implementation precedents. This was a document review, with no Windows integration prototype, game benchmark, or compatibility test run.
