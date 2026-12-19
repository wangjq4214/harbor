# Broadcast Input Routing, Safety Shutoffs, and Visual Warning Chrome

**Ticket ID:** T0003
**Source:** [Spec 0065](../../spec/0065-pane-navigation-resizing-and-broadcast-input.md) (`R4`, `R5`)
**Status:** Done

## Goal

Implement opt-in per-tab broadcast input routing (`harbor-server`) with automatic single-pane/maximize safety shutoffs, and render unmistakable warning borders, a persistent `BROADCAST` badge with a one-click turn-off control, and a tab-rail indicator (`harbor-app-ui`).

## Affected Surfaces

- `crates/harbor-server/src/workspace.rs`, `workspace/topology.rs`, `workspace/commands.rs`, `runtime.rs`: add `broadcast_input: bool` (default `false`) to `ServerTab`, toggle guard (`panes.len() > 1 && maximized_pane.is_none()`), automatic shutoff in `PaneActionDto::Maximize` and `remove_session_pane`, and multi-session fan-out for `TerminalInput` (keyboard + IME commit) and `PasteText`.
- `src/remote_session/commands.rs`: dispatch `app.toggle-broadcast-input` and ensure multiline paste confirmation continues to gate before `ClientMessage::PasteText` fans out on the server.
- `crates/harbor-app-ui/src/workspace.rs`, `tab_rail.rs`, `appearance/`: compose high-contrast warning border around every participating pane in a broadcast-active tab, a persistent `BROADCAST` badge/banner with a one-click `app.toggle-broadcast-input` button, and a broadcast indicator on the tab row using `harbor_widget::view!` ([ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md)) and theme/accessibility tokens ([ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).

## Approach

- **Server safety invariants:**
  - `ToggleBroadcastInput` is a no-op if `tab.panes.len() <= 1 || tab.maximized_pane.is_some()`.
  - Entering `PaneActionDto::Maximize` or closing/exiting a pane such that `tab.panes.len() <= 1` unconditionally sets `tab.broadcast_input = false` and marks topology changed.
- **Input isolation & fan-out:**
  - When `tab.broadcast_input` is `true` for the target session's active tab:
    - Fan out `TerminalEvent::Keyboard(_)` (key presses/releases and `TerminalKeyboardEvent::Ime`) to every session in `tab.panes`, collecting and publishing `TerminalUpdate`s (and any `HostEffectDto`) for all updated sessions.
    - Fan out `handle_paste` (`ClientMessage::PasteText`) to every session in `tab.panes` using each session's own `input_modes` (bracketed paste framing).
    - Keep `TerminalEvent::Preedit`, `TerminalEvent::Pointer`, `TerminalEvent::Focus`, search, scrollback actions, and other tabs strictly single-session/tab-local.
- **Unmistakable chrome:** Never allow broadcast mode to be active without rendering the warning border + `BROADCAST` badge + one-click turn-off button across all appearance presets (System, Dark, Light, High Contrast, Reduced Transparency).

## Dependencies and Coordination

- **Blocked by:** T0001 (requires `app.toggle-broadcast-input`, `PaneActionDto::ToggleBroadcastInput`, and `TabSummaryDto::broadcast_input`).
- **Blocks:** T0004.
- **Coordination risks:** Shares `crates/harbor-server/src/workspace/topology.rs` and `crates/harbor-app-ui/src/workspace.rs` with T0002; coordinate `execute_pane_action` and `build_pane_layout` edits cleanly.

## Acceptance

- [x] `harbor-server` tests verify per-tab `broadcast_input` toggle preconditions (`panes.len() > 1 && maximized_pane.is_none()`), keyboard + IME commit + paste fan-out across all panes in the tab, pointer/preedit/search/other-tab isolation, and automatic `broadcast_input = false` when pane count drops to 1 or a pane is maximized.
- [x] `harbor-app-ui` tests verify that when `broadcast_input == true`, participating panes render the warning border, the `BROADCAST` badge/control and tab-rail indicator appear, and clicking the badge/control dispatches `app.toggle-broadcast-input`.

## Out of Scope

- Spatial directional focus and divider resizing (T0002).
- Full E2E suite and bilingual docs (T0004).
