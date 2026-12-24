# Server Control Dispatcher and Workspace Control Operations

**Ticket ID:** T0002
**Source:** [Issue #263](https://github.com/wangjq4214/harbor/issues/263), [Spec 0082](../../spec/0082-cli-control-plane.md), [ADR 0139](../../adr/0139-cli-control-plane-over-harbor-ipc.md)
**Status:** Todo

## Goal

Handle non-displacing one-shot `ConnectMode::Control` connections inside `harbor-server` across `ls`, `new`, `split`, `send`, `capture`, and `focus` while preserving an attached GUI client, synchronizing mutations in real time, injecting `HARBOR_PANE_ID` at every regular-pane spawn site, enforcing surgical single-pane `send`, and excluding `Floating Scratchpad Terminal` in v1.

## Affected Surfaces

- `crates/harbor-server/src/runtime.rs` — accept `ConnectMode::Control`, read one `ControlRequest`, dispatch on the authoritative server loop without modifying `self.attached`, write one `ControlResponse`, and close the control stream.
- `crates/harbor-server/src/workspace.rs`, `crates/harbor-server/src/workspace/session.rs`, `crates/harbor-server/src/workspace/topology.rs`, `crates/harbor-server/src/workspace/commands.rs`, and `crates/harbor-server/src/workspace/restore.rs` — implement control operations, allocate `pane_id` before spawning PTYs so `HARBOR_PANE_ID` matches the assigned pane ID across default, `new`, `split`, and restored panes, and reuse existing GUI broadcast helpers.
- `crates/harbor-server` integration tests — exercise all 6 control operations both headless and with an attached mock GUI stream.

## Approach

- **`ls`:** Build `ControlLsPayload` from regular `groups`, `rail_order`, `active_tab`, `tabs`, and pre-order `panes` (explicitly omitting `scratchpad_session`).
- **`new` / `split`:** Reuse existing group/profile/directory launch validation rules ([ADR 0123](../../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)), return `(tab_id, pane_id, session_id)`, and push `WorkspaceTopologyChanged` + `SetWindowTitle` when a GUI client is attached.
- **`send`:** Route payload (bracketed paste framing by default when enabled, raw when `--no-paste`, optional trailing `\r`, or named `ControlKey` bytes) directly to the resolved target `session_id` — explicitly bypassing `broadcast_target_sessions` (ignores `ServerTab.broadcast_input`) and GUI multiline-paste confirmation. Push `TerminalUpdate` when the terminal produces updates.
- **`capture`:** Invoke `T0001`'s read-only plain-text capture APIs on the resolved regular pane; return a clear error when `--last-command` has no tracked `OSC 133` output or targets an alternate-screen pane.
- **`focus`:** Reuse `ServerWorkspace::focus_session` (expanding collapsed parent `Tab Group`, unmaximizing when targeting another pane in a maximized tab, clearing `unread`/`needs_attention`) for `--pane` or `--tab`. Push `WorkspaceTopologyChanged` + `SetWindowTitle` + `FocusWindow` only when a GUI client is already attached; never spawn `harbor.exe` when headless.
- Reject pane/tab IDs that do not exist or belong to `Floating Scratchpad Terminal`.

## Dependencies and Coordination

- **Blocked by:** `T0001` (requires `ConnectMode::Control` DTOs, `HARBOR_PANE_ID` PTY env support, and read-only `harbor-terminal` capture methods).
- **Blocks:** `T0003` (CLI integration tests require a live server control dispatcher).
- **Coordination risks:** All `pane_id` allocation sites (default tab, `new`, `split`, profile launch, workspace restore) must pass the actual assigned `pane_id` into PTY spawn so `$HARBOR_PANE_ID` always matches `ctl ls`.

## Acceptance

- [ ] `ConnectMode::Control` executes alongside an attached GUI client without disconnecting or displacing it, and pushes `WorkspaceTopologyChanged`, `TerminalUpdate`, `SetWindowTitle`, and `FocusWindow` appropriately on mutations.
- [ ] `ls` returns regular groups, `rail_order`, `active_tab`, tabs, and pre-order panes with all Spec 0082 fields while excluding `Floating Scratchpad Terminal`.
- [ ] `new` and `split` validate absolute existing directories, honor `--group`/`--profile`/`--direction`, return created IDs, and spawned child panes observe matching `HARBOR_PANE_ID`.
- [ ] `send` with `broadcast_input = true` on a multi-pane tab writes strictly to the target pane only, leaves sibling panes untouched, and never triggers a GUI paste-confirmation dialog.
- [ ] `capture` returns plain text for visible viewport, tail `N` lines, and latest `OSC 133` command output without mutating `SelectionBounds` or `view_offset`, and fails cleanly on missing `OSC 133` output or alternate screen for `--last-command`.
- [ ] `focus` expands collapsed groups, unmaximizes when targeting a different pane, clears `unread`/`needs_attention`, sends `FocusWindow` only when attached, and never auto-spawns `harbor.exe`.
- [ ] `cargo test -p harbor-server` passes with new in-process control integration tests.

## Out of Scope

- `harbor.exe ctl` CLI argument parsing, JSON formatting, or Windows `AttachConsole` (`T0003`).
- `Floating Scratchpad Terminal` control operations in v1.
- Auto-starting `harbor-server.exe` or spawning `harbor.exe` from control requests.
