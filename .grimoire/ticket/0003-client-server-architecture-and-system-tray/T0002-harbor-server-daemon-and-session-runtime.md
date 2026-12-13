# Stateful Harbor Server Daemon and Session Runtime

**Ticket ID:** T0002
**Source:** [Spec 0061](../../spec/0061-client-server-architecture-and-system-tray.md); [ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md); [ADR 0045](../../adr/0045-gpu-independent-terminal-core-boundary.md)
**Status:** Todo

## Goal

Implement the headless `harbor-server.exe` daemon that owns all terminal engines (`harbor-terminal`), ConPTY processes and Job Objects (`harbor-pty`), `TabManager` tab/pane topology (`harbor-app`), and configuration watching/reloading, persisting across frontend detaches and cleanly cleaning up on explicit quit.

## Affected Surfaces

- New `harbor-server` binary target (e.g., `src/bin/harbor-server.rs` or dedicated crate/binary with `windows_subsystem = "windows"` in release)
- Existing server-side business logic currently embedded in `src/tab_coordinator.rs`, `src/configuration_watch.rs`, `src/split_launch.rs`, `src/profile_launch.rs`, `src/profile_save.rs`, and `src/shell/configuration.rs` (extracted/shared cleanly without pulling `wgpu`/`winit` into `harbor-server`)
- `harbor-ipc` server listener and single-client session coordinator

## Approach

- Run a single-instance Named Pipe server loop on the instance's isolated pipe (exiting cleanly or signaling if an instance is already running for that pipe).
- Own `TabManager`, `Terminal` instances, PTY reader threads, resize barrier/transactions, and `config.toml` file watching/atomic reload (`ADR 0059`–`0062`) strictly on the server without initializing `wgpu` or `winit` windows.
- Support single-client attachment: on attach, if zero tabs exist, create a fresh default tab automatically, then send a complete workspace/tab/pane + terminal snapshot; while attached, stream incremental updates, route input/resize/commands, and forward host-side effects (clipboard, OSC 8 URLs, titles, floating notices) to the client.
- Handle detach (client closing window or closing the last remaining tab) without killing remaining tabs/PTYs (for window close) and staying alive with zero sessions (for last-tab close).
- On a second client connecting solely to request focus while a frontend is already attached, signal the attached frontend to focus/restore itself and reject/close the duplicate attach cleanly.
- On explicit shutdown (`Quit` command or tray quit hook), terminate all shells/Job Objects, notify any attached client to close, and exit cleanly.

## Dependencies and Coordination

- **Blocked by:** T0001 (requires `harbor-ipc` transport and protocol definitions).
- **Blocks:** T0003 (tray host embeds into the `harbor-server` lifecycle and dispatches open/focus/new-tab/quit); T0004 (frontend `harbor.exe` attaches to and is verified against `harbor-server.exe`).
- **Coordination risks:** Shared business modules (`tab_coordinator`, `configuration_watch`, `split_launch`, `profile_*`) must not break existing single-process compilation until T0004 completes the client switchover, or should be cleanly decoupled into server/shared modules.

## Acceptance

- [ ] `harbor-server.exe` builds without `wgpu` or `winit` runtime dependencies in its binary execution path and runs headlessly on Windows.
- [ ] Headless IPC client integration tests verify: (a) auto-creating a default tab on attach when 0 sessions exist, (b) PTY command execution continuing across client detach and reattach with full scrollback/output intact, (c) closing the last tab leaving the server alive with 0 sessions, (d) duplicate-launch focus signaling when a client is already attached, and (e) explicit Quit cleanly terminating child PTYs/Job Objects and exiting.
- [ ] `config.toml` reload transactions apply to server-owned sessions and broadcast updated appearance/keybinding state to the attached client.

## Out of Scope

- Windows system tray UI (`Shell_NotifyIconW`) and context menu (covered in T0003).
- Refactoring `harbor.exe` GUI shell (covered in T0004).
- Multi-window simultaneous attachment.
