# Verification and Bilingual Documentation

**Ticket ID:** T0004
**Source:** [Spec 0065](../../spec/0065-pane-navigation-resizing-and-broadcast-input.md) (`R6`, `E1`–`E6`), [GitHub Issue #267](https://github.com/wangjq4214/harbor/issues/267)
**Status:** Todo

## Goal

Verify spatial pane focus, keyboard/mouse divider resizing, and broadcast input end to end (client-server IPC + `dx12-warp` GPU UI), update English and Simplified Chinese user documentation, and pass all workspace quality gates.

## Affected Surfaces

- `tests/client_server_e2e.rs` (and/or `crates/harbor-app-ui/tests/pane_layout.rs`, `pane_input.rs`): end-to-end coverage for `E1`–`E6` (directional focus, keyboard + mouse ratio sync across topology/reattach, broadcast keyboard/IME/paste fan-out, safety shutoffs on close/maximize, warning chrome rendering, and one-click shutoff).
- `docs/app/panes.md` & `docs/zh-CN/app/panes.md`: document directional focus (`Alt+Arrow`), keyboard divider resizing (`Alt+Shift+Arrow`), and opt-in broadcast input (scope, safety shutoffs, and visual warning chrome).
- `docs/app/commands.md` & `docs/zh-CN/app/commands.md`: add all nine new `app.*` command IDs, default shortcuts (`Alt+Arrow`, `Alt+Shift+Arrow`, `None` for `app.toggle-broadcast-input`), preconditions, and Command Palette behavior per [ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md).

## Approach

- Add focused E2E and `dx12-warp` UI tests covering the full Spec 0065 `E1`–`E6` matrix without weakening existing pane/PTY assertions.
- Synchronize `docs/app/{panes,commands}.md` and `docs/zh-CN/app/{panes,commands}.md` so `scripts/docs/check_docs.py` (via `check_quick.ps1`) verifies link/heading/translation parity.
- Run all required gates after final edits:
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`

## Dependencies and Coordination

- **Blocked by:** T0002 (spatial focus and divider resizing), T0003 (broadcast input routing and warning chrome).
- **Blocks:** None.
- **Coordination risks:** Update documentation only against final implemented command IDs, default bindings, and visual indicator wording.

## Acceptance

- [ ] Client-server E2E and `dx12-warp` UI tests covering `E1`–`E6` pass.
- [ ] `docs/app/panes.md`, `docs/zh-CN/app/panes.md`, `docs/app/commands.md`, and `docs/zh-CN/app/commands.md` accurately document all delivered commands, bindings, and broadcast safety behavior.
- [ ] `pwsh -NoProfile -File scripts/dev/check_quick.ps1`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, and `dx12-warp` GPU tests pass after final edits.

## Out of Scope

- New feature additions beyond [Spec 0065](../../spec/0065-pane-navigation-resizing-and-broadcast-input.md).
