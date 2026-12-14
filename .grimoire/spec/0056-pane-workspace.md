# Pane Workspace with Environment-Aware Splitting

**Spec ID:** 0056
**Status:** Implemented (PR #227); manual desktop and remote acceptance outstanding
**Date:** 2026-11-16
**Sources:** [Issue #158](https://github.com/wangjq4214/harbor/issues/158)

## Implemented Contract Summary

Horizontal/vertical workspace splits, draggable ratios, maximize/restore, `Ctrl+W` (close pane) / `Ctrl+Shift+W` (close tab), natural shell-exit auto-close, and environment-aware same-context splitting with automatic `[shell]` fallback are implemented in [`crates/harbor-app/src/pane_layout.rs`](../../crates/harbor-app/src/pane_layout.rs), [`crates/harbor-widget/src/widgets/split_pane.rs`](../../crates/harbor-widget/src/widgets/split_pane.rs), [`src/remote_session/commands.rs`](../../src/remote_session/commands.rs), and [`crates/harbor-server/src/workspace.rs`](../../crates/harbor-server/src/workspace.rs), and documented in [panes.md](../../docs/app/panes.md), [commands.md](../../docs/app/commands.md), and [compatibility.md](../../docs/terminal/compatibility.md).

Cross-window movement, layout persistence, and automatic agent relaunch on split remain out of scope for #158.

## Delivery and Outstanding Acceptance

Implementation was merged in PR #227 (`504644b`).

### Corrective Repairs Preserved in Delivered Behavior

- **Shifted native pane-cycle defaults:** Built-in pane-cycle defaults register shifted logical symbols (`Ctrl+Shift+{` / `Ctrl+Shift+}`) without altering explicit user bindings.
- **Unfocused-exit survivor focus:** Runtime reconciliation restores the nearest stable focus handle when an unfocused sibling closes without stealing focus.
- **Bounded pending-authentication resize:** The 240-logical-pixel pending-authentication overlay follows its mounted allocation/DPI/accepted metrics via at most one bounded Host resize admission per turn.
- **Buffered startup OSC 52 gating:** Publication waits for bounded parser progress past the raw readiness marker offset while discarding startup clipboard side effects.
- **Post-READY exit lifecycle:** Attempt-qualified `READY` ends fallback eligibility; premature child exit fails cleanly after native cleanup instead of launching a default-shell replacement.

### E1–E12 Acceptance Dispositions

Model, mounted-input, offscreen `dx12-warp`, real local ConPTY, and isolated custom-key HWND native-window probe observations exist for the delivered implementation. They do **not** establish full desktop or remote acceptance.

| Scenario | Disposition | Boundary and remaining observation |
| --- | --- | --- |
| `E4`, `E10`, `E11` | **PASS (scoped)** | Covered by unit, mounted, `dx12-warp`, and native ConPTY/configuration-reload suites (both-stage failure cleanup, binding overrides/conflicts/consumption, unequal visible/hidden reload and compensation). Does not certify remote pending-auth UX or manual desktop font/DPI runs. |
| `E2`, `E3` | **BLOCKED** | Controlled WSL (`wsl -d <distro>`) and direct-SSH targets with normal authentication and pre-existing opt-in bash integration were not supplied; no remote connection was attempted. |
| `E1`, `E5`, `E6`, `E7`, `E8`, `E9`, `E12` | **NOT RUN** (complete desktop scenarios) | Bounded local ConPTY, mounted, offscreen WARP, and isolated HWND probe subcases pass, but manual native desktop observations remain pending: original native content visual retention (`E1`), simultaneous native output/drag/cross-monitor DPI (`E5`), native hidden render/blink/inactive-tab restoration (`E6`), physical keyboard/IME/candidate/mouse/clipboard routing (`E7`), native confirmation/search exit races (`E8`), physical default close chords and rail close (`E9`), and combined sustained native output/resize/fallback resource behavior (`E12`). |
