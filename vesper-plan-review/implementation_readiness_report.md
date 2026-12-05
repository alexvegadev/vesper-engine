# Stage 9 — Implementation readiness

**Verdict — the roadmap needs more detail before implementation.** The reviewers evaluated lines 74–97 using the Rust starter package as the baseline. Implementation and codebase reviewers applied the readiness standard. The proposed program behavior is prospective.

## Implementation readiness

| ID | Severity | Plan lines | Finding |
| --- | --- | --- | --- |
| R1 | Blocker | 74–97 | List the exact per-phase paths to create, modify, and delete. State how the Cargo workspace change would treat the existing manifest and entry point. |
| R2 | Blocker | 77 | Choose the package and binary layout, dependencies and features, pipe identity and access, framing, commands, errors, startup, and reconnection. |
| R3 | Blocker | 78–79 | Specify supported builds, attachment, recovery and fallback, monitor surface lifecycle, and measured rendering acceptance. |
| R4 | Blocker | 82–83 | Choose and package a playback backend. Define hardware and fallback behavior and controls. Specify pause precedence for fullscreen, battery, and lock. |
| R5 | Major | 86–87 | Define GUI actions, daemon commands, persistence, tray lifetime, and hotkey conflict and monitor fallback rules. |
| R6 | Major | 90–92 | Specify loopback/FFT, mute scope and restore, optional WebView2 and missing runtime behavior, and palette/contrast/system restore rules. |
| R7 | Blocker | 95–97 | Specify supported providers and error behavior, a versioned manifest and resource validation, one installer technology, and update selection, verification, handoff, and failure recovery. |
| R8 | Major | 74–97 | Define build/test commands, results, and interactive Windows verification cases at each phase. Include failure cases. |

## Codebase details

| ID | Severity | Plan lines | Finding |
| --- | --- | --- | --- |
| E1 | Blocker | 82, 95, 97 | Backend, provider list, and installer choices determine build prerequisites and release artifacts. They remain open. |
| E2 | Major | 76–97 | The exact file scope, root package role, members, binary entry points, and disposition of `src/main.rs` are missing. |
| E3 | Major | 77–79 | Initial pipe contracts, attachment and recovery, monitor/DPI handling, and FPS measurement are unresolved. |
| E4 | Major | 82–92 | Backend pause/release, watcher precedence, settings and hotkey actions, audio filtering, WebView2 fallback, and registry failure handling are unresolved. |
| E5 | Major | 95–97 | The package schema, catalog errors, resource validation, and update verification and recovery are missing. |
| E6 | Major | 76–97 | Phases lack executable checkpoints and edge cases for shell/display, IPC, power, package, and update failures. |

## Roadmap wording

| ID | Severity | Plan lines | Finding |
| --- | --- | --- | --- |
| T1 | Major | 78–79 | Name the operation, supported builds, FPS conditions, and minimum multi-monitor behavior. |
| T2 | Major | 82, 97 | Mark the backend and installer alternatives as pending decisions with criteria, or name the chosen option. |
| T3 | Major | 83, 90, 92 | Specify the battery transition, audio affected by auto-mute, and the check performed after palette extraction. |
| T4 | Nit | 82 | Give the concrete reason to choose libmpv2 in place of a relative speed claim. |
| T5 | Nit | 85, 87, 89 | Use consistent component and menu names. |
| T6 | Nit | 95–96 | Name the required initial providers and describe package contents directly. |
