# Scratchpad Controller, Commands, and Focus/Bridge Routing

**Ticket ID:** T0002
**Source:** [Issue #296](https://github.com/wangjq4214/harbor/issues/296), [Spec 0080](../../spec/0080-floating-scratchpad-terminal.md)
**Status:** Todo

## Goal

Implement the application-layer scratchpad controller, `AppCommand` registry (`Ctrl+Shift+J` default), Command Palette integration, clean `Esc`/PTY focus routing, and `harbor` host `TerminalWidgetBridge` wiring for live scratchpad sessions.

## Affected Surfaces

- `crates/harbor-app/src/command.rs` — add `ToggleScratchpad` (`app.toggle-scratchpad`, default `Ctrl+Shift+J`), `PromoteScratchpadToTab`, and `CloseScratchpad` with source-aware availability and Command Palette entries.
- `crates/harbor-app/src/workspace.rs` (and dedicated scratchpad controller module in `crates/harbor-app/src/`) — manage presentation state (`Closed`, `Expanded`, `Minimized`), session-remembered floating rect (centered/lower-center default, clamped to main window bounds), `2500ms` idle-ghost timer (`HIDDEN_BUTTON_IDLE_DELAY`) waking on hover or scratchpad unread/attention activity, and dedicated scratchpad `FocusHandle`.
- `src/remote_session.rs`, `src/remote_session/commands.rs`, `src/remote_session/pane_registry.rs`, `src/shell.rs` — attach/detach `TerminalWidgetBridge` for the server-owned scratchpad `SessionIdDto` using `SharedTerminalRenderResources`, dispatch scratchpad IPC commands, and restore live session state on client reattach.

## Approach

- Keep scratchpad UI presentation state (`Closed` / `Expanded` / `Minimized`) in `harbor-app` separately from `PopupSlot` ([ADR 0077](../../adr/0077-extensible-exclusive-application-popups.md)), so Command Palette, Confirmation Overlay, Quick Save, and Search Bar can open above the expanded scratchpad without collapsing it.
- Reuse the idle timer semantics of `crates/harbor-app/src/rail_hover.rs` (`2500ms` idle delay, wake on hover/activity) for the minimized scratchpad state.
- Route keyboard input and terminal focus cleanly: when the scratchpad is expanded and focused (and no `PopupSlot` modal is open), `Esc` and terminal keys go straight to the scratchpad `TerminalWidgetBridge` PTY without leaking to underlying panes; keep `Ctrl+F` scoped to the main workspace in v1.
- When `WorkspaceTopologyChanged` reports that the scratchpad was promoted to a tab or closed (including shell exit), transition client state cleanly to `Closed` and focus the promoted tab when promoted.

## Dependencies and Coordination

- **Blocked by:** [T0001](./T0001-server-ipc-scratchpad-session-lifecycle.md) (requires `PROTOCOL_VERSION == 17` and server scratchpad lifecycle/promote handlers).
- **Blocks:** [T0003](./T0003-floating-scratchpad-portal-ui-and-corner-pill.md) (UI presentation consumes the controller state, rect clamping, idle-ghost signal, and commands).
- **Coordination risks:** Shared `crates/harbor-app/src/workspace.rs` and `crates/harbor-app/src/command.rs`; expose clean controller methods before `T0003` modifies `crates/harbor-app-ui`.

## Acceptance

- [ ] `app.toggle-scratchpad` defaults to `Ctrl+Shift+J`, supports `[keybindings]` TOML overrides, and Command Palette availability reflects live scratchpad presence for promote/close commands.
- [ ] Controller tracks `Closed`/`Expanded`/`Minimized`, computes centered/lower-center default bounds, clamps drag/resize rects to window size, and transitions to idle ghost after `2500ms` (waking on hover or unread/attention activity).
- [ ] While expanded and focused, `Esc` and terminal keys route exclusively to the scratchpad PTY without leaking to underlying panes; `Ctrl+F` remains scoped to the main workspace.
- [ ] Host `TerminalWidgetBridge` attaches to the server scratchpad session, updates across tab switches and hot client reattach, and cleans up on close/exit/promote.

## Out of Scope

- `harbor-app-ui` widget tree, glass styling, pointer drag/resize handles, and corner pill rendering (covered in `T0003`).
- In-scratchpad search bar (`Ctrl+F`).
