# IPC Control Protocol, `HARBOR_PANE_ID` Injection, and Read-Only Capture APIs

**Ticket ID:** T0001
**Source:** [Issue #263](https://github.com/wangjq4214/harbor/issues/263), [Spec 0082](../../spec/0082-cli-control-plane.md), [ADR 0139](../../adr/0139-cli-control-plane-over-harbor-ipc.md)
**Status:** Todo

## Goal

Establish the `harbor-ipc` v19 `ConnectMode::Control` wire contract, enable `HARBOR_PANE_ID=<pane_id>` injection for spawned child PTYs, and add strictly read-only plain-text capture APIs to `harbor-terminal` (visible viewport, tail `N` lines including scrollback, and latest `OSC 133` command output) with zero mutation to selection or `view_offset`.

## Affected Surfaces

- `crates/harbor-ipc/src/lib.rs`, `crates/harbor-ipc/src/protocol.rs` (and codec tests) — bump `PROTOCOL_VERSION` from `18` to `19`, add `ConnectMode::Control`, and define typed `Encode`/`Decode` control DTOs.
- `crates/harbor-pty` (`lib.rs`, `windows.rs`, tests) — support injecting `HARBOR_PANE_ID` cleanly alongside existing default child env entries (`TERM_PROGRAM`, `TERM_PROGRAM_VERSION`).
- `crates/harbor-terminal` (`src/lib.rs`, `src/screen.rs`, tests) — add non-mutating plain-text extraction methods for visible viewport, tail `N` lines (primary scrollback + viewport; viewport-only on alt screen), and latest retained `OSC 133` command output.

## Approach

- Keep zero new external dependencies; derive `harbor_ipc_macros::{Encode, Decode}` for all new control messages (`ControlRequest`, `ControlResponse`, `ControlError`, `ControlLsPayload`, `ControlGroupDto`, `ControlTabDto`, `ControlPaneDto`, `ControlSpawnResult`, `ControlCaptureMode`, `ControlCapturePayload`, `ControlKey`, `ControlSendTarget`, `ControlFocusTarget`, etc.).
- Cover every `ls` metadata field required by Spec 0082 (groups, `rail_order`, `active_tab`, tabs, pre-order panes with `cwd`, `rows`, `cols`, `is_alt_screen`, `unread`, `needs_attention`, `command_status`, `progress`, `program_status`, `profile_id`).
- Ensure `harbor-terminal` read-only extraction does **not** call `Terminal::select_and_extract_command_output` (which mutates visual selection). Extract text directly from `Screen` / `logical_content` without touching `SelectionBounds` or `view_offset`.
- Update existing `PROTOCOL_VERSION` assertions in `crates/harbor-ipc` tests to `19`.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** `T0002` (server control dispatcher and workspace ops), `T0003` (CLI control client wire encoding/decoding).
- **Coordination risks:** Bumping `PROTOCOL_VERSION` to `19` requires lockstep expectation updates in downstream IPC tests when `T0002` and `T0003` land.

## Acceptance

- [ ] `harbor_ipc::PROTOCOL_VERSION == 19`, and `ConnectMode::Control` plus all control request/response/error DTOs pass binary round-trip encode/decode tests.
- [ ] `harbor-pty` unit tests confirm `HARBOR_PANE_ID` is injected into spawned child environment blocks with the supplied pane ID.
- [ ] `harbor-terminal` read-only capture methods return expected plain UTF-8 text for visible viewport, `--lines N` (including primary scrollback, bounded to available rows, viewport-only on alternate screen), and latest `OSC 133` command output (returning error/none when absent or on alternate screen).
- [ ] Capture unit tests assert `SelectionBounds` and `view_offset` are identical before and after every capture mode.
- [ ] `cargo test -p harbor-ipc -p harbor-pty -p harbor-terminal` passes.

## Out of Scope

- Server accept-loop/dispatcher integration (`T0002`).
- CLI parsing, JSON formatting, or Windows `AttachConsole` (`T0003`).
- `--ansi` SGR escape output or `Floating Scratchpad Terminal` control DTOs.
