# Stage 6 — Comprehension

## What this proposes

Build a native Rust application for Windows 10 and 11 that renders animated wallpapers behind the desktop icons. A background daemon would coordinate per-monitor rendering, playback policies, playlists, and commands from a CLI and graphical interface. The roadmap starts with desktop hosting and a shader prototype, then adds hardware-decoded video, the native interface, audio and web support, accent-color synchronization, and distribution.

## How the existing system works, per this document

The document describes a proposed application architecture alongside an existing Windows desktop mechanism. In the traditional mechanism, a message to `Progman` creates a `WorkerW` window behind the icon view, and the renderer window attaches to that part of the hierarchy. The document says Windows 11 24H2 and later can arrange `WorkerW` differently, so the proposed Desktop Host would resolve the parent dynamically. Foreground-window geometry, Windows notification state, and system audio sessions would supply signals for the proposed pause and mute policies.

## Findings

| ID | Severity | Plan lines | Finding |
| --- | --- | --- | --- |
| C1 | Major | 7–11, 61–66 | The stated detection and release promises exceed the defined fullscreen and pause behavior. A reader cannot infer how windowed 3D loads or `QUNS_BUSY` are treated or what allocations remain. |
| C2 | Major | 10–12, 19, 36–40, 66–72 | Manual, fullscreen, battery, and per-app rules can conflict. Pausing during a fullscreen pause and then closing the game has no defined outcome. Monitor scope is also open. |
| C3 | Major | 23–40, 72 | Process ownership of desktop windows, render backends, tray, and hotkey remains unclear. The reader cannot infer what survives closing the library. |
| C4 | Major | 37–38, 58–59, 71–72 | Criteria for a valid parent or failed attach are missing, as is the connection between topology changes and host recovery. |
| C5 | Major | 17–18, 38–39, 59, 91 | The plan fails to define which web input is supported and how it coexists with icon interaction and no activation. |
| C6 | Major | 12, 19, 72, 87 | The cursor monitor and active monitor are ambiguously interchangeable. The wallpaper command target and multi-monitor defaults need definitions. |
| C7 | Major | 11, 40, 68–69, 90 | The document alternates between audible playback and active audio sessions. It leaves session filtering, volume restoration, own audio in the reactive mix, and latency undefined. |
| C8 | Major | 13, 31, 40, 72, 92 | Palette extraction and contrast checks are conflated. Specify the pair, threshold, fallback, and source output for a system-wide accent. |
| C9 | Major | 14, 17–19, 76–97 | MKV, playlists, per-app rules, cursor effects, and MotionBGS lack clear delivery commitments. |
| C10 | Major | 77–83 | Stable 60 FPS, basic multi-monitor support, and the video library choice lack test conditions or a decision gate. |
| C11 | Major | 86, 94–97 | The local import and apply path before packages exist is unclear, as is what catalogs actually supply. |
| C12 | Nit | 31, 38, 46, 58–59, 68–69 | A brief definition or reference for the shell icon view, DWM, and MPRIS would help the reader follow their roles. |

The reviewer read the complete comprehension persona and all 97 lines of the plan. The baseline was intentionally limited to the document for this stage.
