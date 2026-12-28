# Client-Server Architecture and Resident Tray Daemon

**Status:** Active
**Date:** 2026-12-13
**Applies to:** `crates/harbor-server/`, `crates/harbor-ipc/`, `src/ipc_client.rs`, `src/remote_session.rs`
**Enforced by:** `tests/client_server_e2e.rs`, `crates/harbor-ipc/tests/named_pipe_roundtrip.rs`, `crates/harbor-server/tests/server_runtime.rs`
**Revisit when:** Harbor reverts to a single-process desktop architecture or changes the dual-binary local Named Pipe boundary.
**Extended by:** [ADR 0131](./0131-dev-and-named-instance-server-isolation.md) (adds debug-build directory-scoped isolation, explicit named instances, isolated `tab-groups.json` state, and distinct dev tray labeling while preserving release Installed single-instance behavior).

## Context

Harbor previously ran as a single desktop process owning window lifecycle, `wgpu`/`harbor-widget` rendering, `harbor-terminal`, and `harbor-pty` handles together, so closing the main window terminated all running shells. Because `harbor-terminal` already isolated a GPU-independent core and incremental update snapshots ([ADR 0045](./0045-gpu-independent-terminal-core-boundary.md)), Harbor split into a stateful background daemon and a lightweight GUI client.

## Decision

1. **Stateful Server (`harbor-server.exe`) and Thin Frontend (`harbor.exe`):**
   - `harbor-server.exe` owns `harbor-pty` child processes/Job Objects, VT parsing, `harbor-terminal` screen/scrollback/selection/resize state, `harbor-app` `TabManager` topology, and config watching/reloading.
   - `harbor.exe` handles window management, `harbor-widget`/`wgpu` presentation of server snapshots/deltas, input capture, and host-side UI effects (clipboard, hyperlinks, notifications, dialogs).
2. **Resident Windows System Tray Daemon:** `harbor-server.exe` owns the system tray icon and remains alive even with zero sessions until an explicit user "Quit" action cleanly terminates all sessions, closes any attached window, and exits.
3. **Single Attached Frontend Window (v1) & Detach Lifecycle:** Closing the window (`×`) or last tab detaches/exits `harbor.exe` (releasing GPU/window resources) while sessions continue in `harbor-server.exe`; re-opening restores tabs/panes (or creates a fresh tab if zero sessions exist). Launching while attached focuses the existing window; explicit Quit exits directly without extra confirmation in v1.
4. **Dual Binaries over Local Windows Named Pipe:** Ship `harbor.exe` and `harbor-server.exe` communicating over a user-scoped Windows Named Pipe (additionally scoped by install directory when `harbor.portable` is present per [ADR 0057](./0057-windows-installation-and-portable-isolation.md)), bundled together in MSI/ZIP packaging with diagnostics covering both processes ([ADR 0113](./0113-diagnostics-crash-reporting-and-release-readiness.md)).

## Alternatives Rejected

- **PTY-only byte-stream server** (reattach would lose semantic screen/scrollback/resize/tab/pane topology), **single-process hide-to-tray** (retains GPU resources and ties session lifetime to UI stability), **single binary with `--server`**, **auto-exit at 0 sessions**, and **v1 multi-window/network transport**.

## Consequences

- Closing the GUI releases GPU/window resources without interrupting shells or agents, and reattaching restores full terminal state immediately.
