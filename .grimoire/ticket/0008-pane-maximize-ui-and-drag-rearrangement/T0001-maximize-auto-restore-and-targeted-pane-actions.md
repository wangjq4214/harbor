# Maximize Auto-Restore and Targeted Pane Actions

**Ticket ID:** T0001
**Source:** [Issue #297](https://github.com/wangjq4214/harbor/issues/297), [Spec 0078](../../spec/0078-pane-maximize-ui-and-drag-rearrangement.md), [ADR 0135](../../adr/0135-pane-maximize-affordances-and-drag-rearrangement.md)
**Status:** Todo

## Goal

Enable pane split, navigation, and resize commands to automatically exit maximized state before executing, update `AvailabilityPolicy` / Command Palette availability accordingly (while preserving `Broadcast Input` gating), and add targeted `PaneIdDto` maximize/close actions over `harbor-ipc` so unfocused pane UI pills act on their own pane.

## Affected Surfaces

- `crates/harbor-ipc/src/lib.rs` and `crates/harbor-ipc/src/protocol.rs` — extend `PaneActionDto` with targeted pane maximize/close variants and bump `PROTOCOL_VERSION` from `15`.
- `crates/harbor-server/src/workspace/topology.rs` — auto-restore before `Next`, `Previous`, `FocusDirection`, and `ResizeDirection` (confirming `SplitHorizontal`/`SplitVertical` continue clearing `maximized_pane`), handle targeted maximize/close while preserving `clear_broadcast_if_single_or_maximized` and `mark_workspace_state_dirty`.
- `crates/harbor-app/src/command.rs` — update `availability_policy` so `FocusLeft/Right/Up/Down` and `ResizeLeft/Right/Up/Down` remain available on maximized multi-pane tabs while `ToggleBroadcastInput` stays `AvailabilityPolicy::MultiPaneUnmaximized`, and support targeted pane Maximize/Close command routing.
- `crates/harbor-app-ui/src/workspace/tests/palette_commands.rs` (and related remote command dispatch in `src/remote_session/commands.rs`) — align tests and IPC mapping with updated availability and targeted actions.

## Approach

- Introduce a multi-pane availability check (or update `AvailabilityPolicy` variants) that permits navigation/resize when `pane_count > 1` regardless of `maximized`, keeping `ToggleBroadcastInput` strictly gated to unmaximized multi-pane tabs.
- In `execute_pane_action_inner`, replace the early-return `active_multi_pane_unmaximized_mut` guard for `Next`, `Previous`, `FocusDirection`, and `ResizeDirection` with a helper that exits `maximized_pane` first when `panes.len() > 1`. Keep `ToggleBroadcastInput` gated on unmaximized multi-pane tabs.
- Keep `app.maximize-pane` (`PaneCommand::Maximize`) default chord `Ctrl+Shift+M` as the single-key toggle; ensure targeted maximize/close validate that the requested `PaneIdDto` belongs to the active tab and never affect another pane on invalid IDs.

## Dependencies and Coordination

- **Blocked by:** none.
- **Blocks:** T0002 (per-pane hover pill actions require targeted maximize/close and auto-restore semantics).
- **Coordination risks:** Shares `PaneActionDto` / `PROTOCOL_VERSION` and `topology.rs` with T0003.

## Acceptance

- [ ] Invoking `SplitHorizontal`, `SplitVertical`, `FocusLeft/Right/Up/Down`, `Next`, `Previous`, or `ResizeLeft/Right/Up/Down` while a pane is maximized exits maximized state first and executes the command.
- [ ] Command Palette availability allows split, navigation, and resize commands on maximized multi-pane tabs, while `ToggleBroadcastInput` remains disabled when maximized and clears automatically when entering maximize or dropping to `<= 1` pane.
- [ ] Targeted Maximize and Close actions accept an explicit pane target and operate on that pane even when it is not focused, without mutating state on invalid pane IDs.
- [ ] `Ctrl+Shift+M` continues to toggle maximize/restore on the focused pane.
- [ ] Unit tests pass across `harbor-server`, `harbor-app`, and `harbor-app-ui`, plus `pwsh -NoProfile -File scripts/dev/check_quick.ps1`.

## Out of Scope

- Hover pill and maximized status pill UI rendering (T0002).
- Drag-to-rearrange, swap, edge dock, or cross-tab detach/merge (T0003).
- Right-click pane context menu.
