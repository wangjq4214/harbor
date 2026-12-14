# Client-Server Architecture and Resident Tray Daemon

**Status:** Proposed
**Date:** 2026-12-13

## Context

Harbor currently runs as a single Windows desktop process in which `Shell` and `TabCoordinator` own window lifecycle, GPU presentation (`wgpu` / `harbor-widget`), terminal engines (`harbor-terminal`), and PTY/ConPTY Job Object handles (`harbor-pty`) together. Closing the main window exits the event loop and terminates all running terminal sessions.

`harbor-terminal` already isolates screen state, VT parsing, input handling, selection, and PTY I/O behind a GPU-independent core and incremental update snapshots ([ADR 0045](./0045-gpu-independent-terminal-core-boundary.md)). The owner requested switching Harbor to a Client/Server architecture so closing the frontend UI allows terminal sessions to continue running in the background with a persistent system tray icon.

Evaluated alternatives:
- **PTY-only byte-stream server:** Rejected because reattaching a frontend would require replaying raw byte history or losing semantic screen/scrollback/tab/pane state; keeping full terminal state on the server preserves coherent viewports, resize state, and tab/pane topology.
- **Single-process hide-to-tray:** Rejected because keeping the GUI/wgpu runtime alive in the background retains GPU surfaces/device resources and ties terminal lifetime to UI process stability.
- **Single binary with `--server` flag:** Rejected in favor of separate `harbor.exe` (frontend) and `harbor-server.exe` (daemon) executables for clearer process boundaries and resource isolation.
- **Auto-exit server when last session closes:** Rejected; the owner chose a resident tray daemon that remains alive with zero sessions until explicitly exited.
- **Multi-window simultaneous attach and remote network transport in v1:** Deferred from initial scope to keep the initial IPC contract, focus handoff, and security boundary simple.

## Decision

1. **Stateful Server (`harbor-server.exe`) and Thin Frontend (`harbor.exe`):**
   - `harbor-server.exe` owns full terminal and workspace state: `harbor-pty` child processes/Job Objects, VT parsing, `harbor-terminal` screen/scrollback/selection/resize state, `harbor-app` `TabManager` (tabs and pane splits), and configuration watching/reloading.
   - `harbor.exe` is a lightweight UI client responsible only for window management, `harbor-widget` / `wgpu` rendering of server-provided snapshots and incremental deltas, input capture, and host-side UI effects (clipboard, hyperlinks, notifications, dialogs).
2. **Resident Windows System Tray Daemon:**
   - `harbor-server.exe` owns and maintains the Windows system tray icon and stays resident even when zero terminal sessions remain.
   - Only an explicit user "Quit" action (from the tray menu or application command) cleanly terminates all sessions, closes any attached frontend window, removes the tray icon, and exits `harbor-server.exe`.
3. **Single Attached Frontend Window (v1) and Detach Lifecycle:**
   - Closing the frontend window (`×`) detaches and exits `harbor.exe` (releasing GPU, wgpu, and OS window resources) while all running tabs and panes continue executing in `harbor-server.exe`.
   - Closing the last remaining tab detaches and closes the frontend window back to the tray with zero sessions; re-opening Harbor from the tray or launching `harbor.exe` when zero sessions exist automatically creates a fresh default tab.
   - Launching `harbor.exe` or activating the tray icon while a frontend window is already attached focuses/activates the existing window rather than opening a second window; when detached, it launches `harbor.exe` and restores the active workspace tabs and panes.
   - Explicit "Quit Harbor" directly cleans up all sessions and exits without an extra confirmation dialog in v1.
4. **Dual Binaries over Local Windows Named Pipe (v1):**
   - Ship two executables (`harbor.exe` and `harbor-server.exe`) communicating exclusively over a local Windows Named Pipe.
   - Pipe naming is scoped to the current Windows user and additionally isolated by installation directory when `harbor.portable` is present ([ADR 0057](./0057-windows-installation-and-portable-isolation.md)).

## Consequences

- Closing the GUI releases GPU/window resources without interrupting background shells, builds, or long-running agents, and reattaching restores full terminal state immediately.
- Requires defining and maintaining a versioned local IPC protocol (`harbor-ipc` or equivalent shared boundary) covering workspace/tab/pane topology, terminal snapshots/incremental updates, input/resize forwarding, and host-side effects.
- Requires MSI and Portable ZIP packaging to bundle both `harbor.exe` and `harbor-server.exe` alongside the existing ConPTY runtime assets ([ADR 0057](./0057-windows-installation-and-portable-isolation.md)).
- Bounded logging, panic reporting, and `harbor --diagnostics` ([ADR 0113](./0113-diagnostics-crash-reporting-and-release-readiness.md)) must cover both client and server processes cleanly without leaking terminal contents.
- Multi-window attachment, CLI control subcommands, and remote transport remain clean future extensions on top of the server boundary.
