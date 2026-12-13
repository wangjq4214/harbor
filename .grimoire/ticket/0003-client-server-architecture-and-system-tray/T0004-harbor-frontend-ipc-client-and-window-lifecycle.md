# Harbor Frontend IPC Client and Window Lifecycle

**Ticket ID:** T0004
**Source:** [Spec 0061](../../spec/0061-client-server-architecture-and-system-tray.md); [ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md)
**Status:** Todo

## Goal

Refactor `harbor.exe` (`Shell`, `TabCoordinator`, and `main.rs`) from owning local PTYs and `Terminal` engines to acting as a thin GPU/widget client attached to `harbor-server.exe`, supporting server auto-start, single-window focus handoff, detach-on-close, last-tab detach, and actionable disconnect recovery UI.

## Affected Surfaces

- `src/main.rs`, `src/shell.rs`, `src/shell/pane_commands.rs`, `src/shell/configuration.rs`, `src/tab_coordinator.rs`, `src/effects.rs`, `src/event.rs`
- `crates/harbor-app/` / `crates/harbor-app-ui/` client-facing terminal presentation bridge (consuming remote `TerminalUpdate` snapshots/deltas rather than direct `Arc<Mutex<Terminal>>` PTY engines)
- `src/clipboard.rs`, `src/hyperlink.rs`, `src/dialog.rs` (handling server-forwarded host effects locally)

## Approach

- On startup, `harbor.exe` checks the instance's Named Pipe:
  - If a frontend is already attached to `harbor-server.exe`, send a focus-existing-window request and exit `harbor.exe` immediately without creating a duplicate OS window.
  - If no server is listening, spawn sibling `harbor-server.exe` detached in the background and wait boundedly for the Named Pipe to become ready before attaching.
- Replace direct local `Terminal`/`Pty` ownership in `TabCoordinator` with an IPC client proxy receiving initial workspace/tab/pane snapshots and incremental `TerminalUpdate` deltas, feeding the existing `harbor-terminal` wgpu renderer and `harbor-app-ui` view tree.
- Forward keyboard, pointer, wheel, IME/preedit, paste, viewport resize, and application commands over IPC; execute host-side effects (clipboard read/write, OSC 8 URL opening, window title updates, floating notices) on the client when requested.
- On OS window close (`×`) or when the server reports the last tab has closed, cleanly send detach (for window close), close the winit window, release `wgpu` resources, and exit `harbor.exe` while leaving `harbor-server.exe` running.
- On server focus/restore or quit commands over IPC, restore/activate the OS window (`SetForegroundWindow`/winit focus) or exit cleanly respectively.
- If the IPC pipe breaks unexpectedly while attached, transition the window into an actionable disconnect overlay/view allowing the user to restart `harbor-server.exe` (and reattach) or exit `harbor.exe`.

## Dependencies and Coordination

- **Blocked by:** T0001 (requires `harbor-ipc` protocol/transport); T0002 (requires running `harbor-server.exe` daemon).
- **Blocks:** T0005 (packaging and E2E acceptance require the migrated `harbor.exe` client).
- **Coordination risks:** Ensure `harbor-widget` / `harbor-app-ui` HMR (`widget-hot-reload` feature) continues to build cleanly after decoupling `TabCoordinator` from local `Pty` ownership.

## Acceptance

- [ ] Launching `harbor.exe` cold automatically starts sibling `harbor-server.exe`, attaches, and renders a live interactive terminal.
- [ ] Closing the `harbor.exe` window (`×`) exits `harbor.exe` (releasing GPU/window resources) while `harbor-server.exe` retains active tabs/panes/processes; re-launching `harbor.exe` restores all tabs, splits, and terminal output.
- [ ] Closing the last tab closes and exits `harbor.exe` while `harbor-server.exe` stays alive with 0 sessions; re-launching `harbor.exe` opens a new default tab.
- [ ] Launching `harbor.exe` while an attached window already exists focuses/restores that window without spawning a second window.
- [ ] Killing `harbor-server.exe` while attached surfaces an actionable disconnect UI with working Restart Server and Exit actions rather than freezing.
- [ ] Existing `harbor` unit/UI tests and `cargo check --all-targets` pass.

## Out of Scope

- Hosting the Windows system tray icon in `harbor.exe` (owned by `harbor-server.exe` in T0003).
- Multiple simultaneous attached frontend windows.
