# End-to-End HMR Verification and Build-Timing Evidence

**Ticket ID:** T0004
**Source:** [Spec 0059](../../spec/0059-fast-rust-hmr-and-app-ui-crate-split.md) (End-to-End Tests, Test Plan, Requirements 1–6)
**Status:** Done (automated gates verified; interactive desktop smoke pending manual run)

## Goal

Verify the complete Phase 1 Rust HMR and UI crate split end-to-end: confirm that presentation edits rebuild only the reloadable UI crate, confirm zero feature-switching cache thrashing, capture `cargo build --timings` evidence, and verify full non-HMR and release parity.

## Affected Surfaces

- Verification execution across `justfile` targets (`hmr-build`, `hmr-watch`, `hmr-run`, `hmr-check`, `hmr-test`, `qa`, `layout-check`, `build-release`).
- Automated HMR smoke test in `src/hot_reload.rs` (extend if needed to assert reloadable crate behavior).
- Any minor doc/command-comment updates in `justfile` or dev docs reflecting the finalized HMR workflow.

## Approach

- Capture `cargo build -p harbor-app-ui --timings` on a single-line presentation edit to verify that `harbor-app`, `harbor-terminal`, and `harbor-widget` remain fresh and record the incremental compile + link duration.
- Execute the warm feature-switch sequence (`just hmr-build` → `just hmr-check`/`hmr-run` → `just hmr-build` with no edits) and verify zero unexpected recompilation.
- Perform an interactive Windows smoke test: launch `just hmr-watch` and `just hmr-run`, run a shell session inside a terminal tab, edit a presentation constant in the reloadable UI crate, and verify the live visual update without dropping the PTY session or terminal buffer.
- Run the full automated quality gates (`just hmr-check`, `just hmr-test`, `just qa`, `just layout-check`, `just build-release`).

## Dependencies and Coordination

- **Blocked by:** T0001, T0002, T0003 (all three Phase 1 implementation tickets must be complete).
- **Blocks:** None.
- **Coordination risks:** None.

## Acceptance

- [x] `cargo build -p harbor-app-ui --timings` on a single-line UI edit shows zero recompilation of `harbor-app`, `harbor-terminal`, and `harbor-widget` (measured: `1.67s`, only `harbor-app-ui` compiled).
- [x] Sequential `just hmr-build` / `just hmr-run` (`cargo build --features widget-hot-reload`) / `just hmr-build` runs with no source changes trigger zero cache-thrashing rebuilds (`0.27s` fresh hit).
- [ ] Interactive `just hmr-watch` + `just hmr-run` session reflects a saved UI presentation edit live while keeping the active PTY session and terminal scrollback intact *(automated cross-DLL reload verified via `just hmr-test`; live GUI session left for manual desktop verification)*.
- [x] `just hmr-check`, `just hmr-test`, `just qa`, `just layout-check`, `just docs-check`, and `just build-release` all pass (release binary verified free of `harbor_dev_dylib.dll`, `harbor_dev_windows_dylib.dll`, and `harbor_app_ui.dll` references).

## Out of Scope

- Implementing the dev-only WebSocket/IPC live incremental widget rendering protocol ([ADR 0114](../../adr/0114-dev-live-widget-protocol-roadmap.md)).
