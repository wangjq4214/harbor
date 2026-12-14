# Local IPC Protocol and Windows Named Pipe Transport

**Ticket ID:** T0001
**Source:** [Spec 0061](../../spec/0061-client-server-architecture-and-system-tray.md); [ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md); [ADR 0057](../../adr/0057-windows-installation-and-portable-isolation.md)
**Status:** Done

## Goal

Establish a shared, versioned local IPC protocol and Windows Named Pipe transport (`harbor-ipc`) with per-user and `harbor.portable` directory-hash pipe isolation so `harbor.exe` and `harbor-server.exe` can exchange workspace topology, terminal snapshots/deltas, input/resize events, host effects, and lifecycle commands reliably.

## Affected Surfaces

- Workspace `Cargo.toml` and new `crates/harbor-ipc/` crate
- Portable mode / pipe-naming helper (aligning with `harbor-config` / `harbor.portable` resolution per ADR 0057)
- Serializable protocol representations bridging `harbor-terminal` (`TerminalUpdate`, `TerminalEvent`, `Preedit`, grid/selection/cursor state) and `harbor-app` (`TabManager` topology, pane splits, titles, commands, notices)

## Approach

- Define a length-prefixed binary (or structured) framing protocol over Windows Named Pipes (`\\.\pipe\...`) with an explicit protocol version handshake that rejects mismatched client/server builds cleanly.
- Derive pipe names deterministically from the current Windows user identity plus, when `harbor.portable` is present beside the executable, a hash of the canonical installation directory so Installed and Portable instances never collide.
- Model explicit single-client attachment semantics, focus-existing-window requests (from duplicate `harbor.exe` launches), detach notifications, server-initiated quit/focus/new-tab messages, full workspace snapshots on attach, incremental `TerminalUpdate` / damage transfers + explicit acknowledgements, keyboard/pointer/paste/IME/resize requests, and host-side effects (clipboard, OSC 8 URLs, notifications, window title updates).

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0002 (server runtime requires IPC listener and protocol types); T0004 (frontend client requires IPC client transport and message codecs).
- **Coordination risks:** T0002 and T0004 depend directly on this message schema; keep terminal snapshot/delta payloads faithful to `harbor-terminal` update acknowledgement invariants (`ADR 0045` / `ADR 0094`).

## Acceptance

- [x] Named Pipe endpoint resolution generates distinct pipe names for Installed vs. Portable (`harbor.portable`) directories and distinct user scopes, verified by unit tests.
- [x] Handshake rejects mismatched protocol versions with a structured error without hanging either endpoint.
- [x] Loopback Named Pipe integration tests verify framed round-trips for attach/detach, focus handoff, workspace/tab/pane topology, terminal snapshots & incremental updates, input/resize/commands, host effects, and quit signals.
- [x] Workspace layout and `cargo test -p harbor-ipc` pass cleanly on Windows.

## Out of Scope

- Remote network sockets (TCP/TLS/SSH) or non-Windows Unix domain sockets.
- Multi-client simultaneous attachment or backward compatibility across different IPC protocol versions.
