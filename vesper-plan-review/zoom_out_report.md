# Stage 5 — Initial zoom out

The reviewers received the complete plan, `Cargo.toml`, and `src/main.rs`. The plan establishes its goal in lines 3–7. The workspace contains a dependency-free Rust starter binary.

| ID | Severity | Plan lines | Finding and proposed change |
| --- | --- | --- | --- |
| Z1 | Major | 76–83 | Phase 1 couples desktop hosting, compatibility across Windows releases, IPC, multiple monitors, and 60 FPS. Give the desktop host an exit gate using one monitor, one renderer, representative builds, Explorer restart, and clean shutdown. |
| Z2 | Major | 12, 23–40, 76–77 | The first prototype has no need for an independent client. Start it in the existing process. Add IPC when an independently invoked UI or CLI needs to control playback. |
| Z3 | Major | 13–19, 35–40, 85–97 | The release boundary is missing. Define a first usable local-wallpaper release with automatic pause. Let a second working backend shape the common interface, and schedule the remaining features independently. |
| Z4 | Major | 7, 10–11, 61–66, 71–79 | Stopping drawing and decoding can leave GPU allocations live. Define measurable limits for resource retention, quiescence, and resume. Calibrate frame rate and detection cadence with a baseline. |
| Z5 | Nit | 46, 58–64, 71–72, 92 | Pick one Win32 binding for the prototype. Record proposed flags, timings, and registry values as hypotheses tied to platform tests. |
| I1 | Major | 10, 19, 39, 66, 72 | Per-output pause conflicts with releasing shared resources when another output stays active. Separate per-output presentation from shared resource ownership, keep a CPU-side resume snapshot, and test teardown after the final consumer suspends. This adds coordination and cold resume latency. |
| I2 | Major | 7–11, 37, 61–66, 83 | Polling every 250–500 ms trades detection delay against idle wakeups. Consider event-triggered reevaluation with slower reconciliation. Measure both paths. This adds subscription lifecycle, coalescing, and fallback latency. |
