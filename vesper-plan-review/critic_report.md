# Stage 7 — Critic review

Three fresh-context reviewers assessed lines 1–73. The design and structural reviewers applied the feature specification standard. The baseline was a dependency-free Cargo package and its starter entry point.

## Design

| ID | Severity | Plan lines | Finding |
| --- | --- | --- | --- |
| D1 | Blocker | 23–54, 58–59 | The architecture lacks evaluated alternatives and decisions at the desktop, video, and application process boundaries. Compare compatibility, cost, packaging, and complexity. Give undecided options a spike and a pass condition. |
| D2 | Major | 3–19 | First-release scope and success measures are missing. Give resource and game-performance targets a Windows and hardware matrix. |
| D3 | Major | 35–39, 58–59, 71–72 | WorkerW discovery only describes the nominal path. Define topology validation, lost-handle recovery, bounded retry, and a static fallback. Verify input and layering. |
| D4 | Major | 7–11, 19, 37, 61–66 | Fullscreen heuristics do not establish arbitrary 3D load or no gaming impact. Define scope, ambiguous windows, quiescence versus release, and measurement. |
| D5 | Major | 12, 23–40, 46–52 | Specify interactive-session ownership, HWND and WebView2 thread affinity, delivery from async workers, pipe access, reconnect, and command failures. |
| D6 | Major | 14, 17, 39, 48–49, 52 | Define trust boundaries for downloads and executable web projects, path and size validation, quotas, origin and permission rules, catalog conditions, and provider failure. |
| D7 | Major | 39, 47–49, 72 | Specify whether video presents independently or crosses into wgpu. Define frame ownership, adapter and synchronization constraints, codec fallback, and packaging. |
| D8 | Major | 19, 37–39, 71–72 | Define durable display identity, coordinate space, hot-plug recovery, adapter layout, and rules for sharing renderer or decoder resources. |
| D9 | Major | 11, 18, 40, 50, 68–69 | Audio latency, qualifying audible sessions, self-audio, output device changes, and restoration need a contract. |
| D10 | Major | 13, 31, 40, 46 | Define contrast, permitted system changes, user opt-in, and ownership of restore when the system accent is edited manually. |

## Structure

| ID | Severity | Plan lines | Finding |
| --- | --- | --- | --- |
| S1 | Blocker | 42–59 | The listed technologies lack comparison, trade-off evidence, and a decision rationale. A difference in shell topology is an OS compatibility case. |
| S2 | Major | 3–19 | The vision describes the motivation. The problem, first-release scope, and deferred capabilities need an explicit statement. |
| S3 | Major | 12, 21–40 | The architecture leaves CLI routing, process boundaries, and audio-to-renderer flow implicit. |
| S4 | Major | 14, 17, 36, 56–72 | Failure outcomes and recovery, trust boundaries, and multi-display/backends scaling limits are missing. |

The heading hierarchy and Markdown syntax are consistent.

## Style and evidence

| ID | Severity | Plan lines | Finding |
| --- | --- | --- | --- |
| Y1 | Major | 7, 10, 61–66 | Calibrate the absolute gaming performance, immediate workload detection, and complete VRAM release claims. Name the measured fullscreen behavior. |
| Y2 | Major | 23, 49, 54 | The iced lineage is separate from architecture equivalence or startup and binary-size evidence on Windows. State the choice and measure the result. |
| Y3 | Major | 58–59 | Identify verified builds, describe how to recognize the intended host, and name the mechanism window hosting or parenting. |
| Y4 | Major | 68–69 | Drop the MPRIS aside unless it affects a decision. Specify qualifying external sessions, restoration, and measured latency. |
| Y5 | Nit | 72 | The claim that the per-monitor approach is the most stable needs comparison or narrower wording. |
| Y6 | Major | 13 | Identify the foreground/background pair and ratio if WCAG is a requirement. |
| Y7 | Nit | 11–12 | Separate power behavior and mute policy and define the monitor a global hotkey targets. |
| Y8 | Nit | 14 | Specify whether catalog assets are publicly visible, downloadable, or openly licensed. |
| Y9 | Nit | 27–31, 36–40, 46, 50–51 | Align labels and distinguish audio capture, session detection, and FFT. Clarify the DWM sync mechanism. |
| Y10 | Nit | 44, 47–48 | Mark DX12 selection and GPU texture delivery as hypotheses until the presenting backend is selected. |
