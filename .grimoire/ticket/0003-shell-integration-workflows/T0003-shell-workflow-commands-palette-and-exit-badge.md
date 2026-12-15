# Shell Workflow Commands, Palette Registration, and Exit-Status Badge

**Ticket ID:** T0003
**Source:** [Spec 0059](../../spec/0059-shell-integration-workflows.md), GitHub Issue #160, [ADR 0119](../../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0040](../../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0111](../../adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md)
**Status:** Open

## Goal

Expose `PreviousPrompt`, `NextPrompt`, and `CopyCommandOutput` as configurable `AppCommand` actions and Command Palette entries, wire them through the frontend IPC client, and display the latest command execution/exit status in a `view!`-composed tab-rail or subtle corner status badge without altering terminal-row `wgpu` rendering.

## Affected Surfaces

- `crates/harbor-app/src/command.rs`, `keybindings.rs`, `tab_manager.rs`, `terminal_view.rs`
- `crates/harbor-app-ui/src/tab_rail.rs`, `workspace.rs`, `palette.rs` (using `harbor_widget::view!` per ADR 0116)
- `src/ipc_client.rs`, `src/remote_session/` (wiring IPC v4 actions, clipboard copy response, and status updates)

## Approach

- Add `AppCommand::PreviousPrompt`, `AppCommand::NextPrompt`, and `AppCommand::CopyCommandOutput` to the shared command registry, Command Palette, and `[keybindings.*]` configuration parser (e.g. default bindings such as `Ctrl+Shift+Up` / `Ctrl+Shift+Down` for prompt navigation and a configurable binding for copy command output, respecting existing binding conflict/override rules and `Confirmation Input Gate`).
- Route actions from the frontend to `harbor-server` over IPC v4 for the active focused pane's `SessionIdDto`; when `CopyCommandOutput` returns selected text, write it to the system clipboard via the existing host clipboard seam and refresh selection presentation.
- Update `TabSnapshot` / workspace view state to carry optional latest `CommandStatus` (`None`, `Running`, `Finished(Option<i32>)`) and render a subtle tab-rail or corner badge in `harbor-app-ui` via `harbor_widget::view!`:
  - Completely hidden when `CommandStatus` is `None` (no OSC 133 metadata).
  - Visually distinguishes running, succeeded (`0`), and non-zero failure (`code`) states without touching terminal-row `wgpu` rendering.

## Dependencies and Coordination

- **Blocked by:** `T0002`.
- **Blocks:** `T0004`.
- **Coordination risks:** `harbor-app-ui` multi-layer UI changes must follow [ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md) (`view!` macro) and preserve `Confirmation Input Gate` ([ADR 0111](../../adr/0111-in-window-liquid-glass-confirmation-overlay.md)).

## Acceptance

- [ ] `PreviousPrompt`, `NextPrompt`, and `CopyCommandOutput` are registered in `AppCommand`, executable via Command Palette and configurable `[keybindings.*]` overrides, and blocked while `Confirmation Input Gate` is active.
- [ ] Invoking `CopyCommandOutput` highlights the resolved command output in the viewport and copies unwrapped text to the clipboard; unsupported/empty sessions degrade gracefully without error popups or corrupt clipboard writes.
- [ ] Latest command status renders in the tab rail or subtle corner badge via `harbor_widget::view!`, distinguishes running / `0` / non-zero exit codes, and is completely hidden when OSC 133 metadata is absent.
- [ ] Terminal-row `wgpu` cell rendering remains untouched.
- [ ] Unit, mounted-UI, and client-server integration tests pass across `harbor-app`, `harbor-app-ui`, and root crate.

## Out of Scope

- Windows ConPTY real-shell verification run and documentation updates (`T0004`).
- Per-row terminal gutter indicators or `NewTab` OSC 7 inheritance.
