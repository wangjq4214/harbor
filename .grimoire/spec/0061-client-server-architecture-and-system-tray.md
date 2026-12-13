# Client-Server Architecture and Resident System Tray

**Spec ID:** 0061
**Status:** Draft
**Date:** 2026-12-13
**Sources:** User refinement conversation (2026-12-13); [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md); [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md); [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md); [ADR 0113](../adr/0113-diagnostics-crash-reporting-and-release-readiness.md).

## Requirements

1. **Stateful Server and Thin Client Split:**
   - `harbor-server.exe` owns all terminal and workspace runtime state: `harbor-pty` child processes and Windows Job Objects, VT parsing, `harbor-terminal` screen/scrollback/selection/resize state, `harbor-app` `TabManager` (tabs, pane splits, active focus, titles), and `config.toml` watching/reloading.
   - `harbor.exe` acts as a thin GUI client owning only OS windows, `harbor-widget` / `wgpu` rendering of server snapshots and incremental updates, user input capture, and client-local UI/host effects (clipboard, OSC 8 hyperlink opening, in-window overlays, floating notices).

2. **Detach on Window Close with Background Persistence:**
   - Closing the frontend window (`×` / OS window close) cleanly detaches `harbor.exe` from `harbor-server.exe` and exits `harbor.exe`, releasing all `wgpu`, DirectComposition, and window resources.
   - All running tabs, panes, shells, and background commands continue executing uninterrupted inside `harbor-server.exe`.

3. **Resident Windows System Tray Icon:**
   - `harbor-server.exe` hosts a Windows notification area (system tray) icon for its entire lifetime, including when zero terminal sessions remain.
   - Left-click or double-click on the tray icon opens the Harbor window (if detached) or focuses/activates it (if already attached).
   - Right-click opens a context menu containing at least: **Open / Focus Window**, **New Tab**, and **Quit Harbor**.

4. **Last-Tab Close and Explicit Quit Semantics:**
   - Closing the last remaining tab detaches and closes the frontend window back to the tray with zero active sessions while `harbor-server.exe` stays resident.
   - Re-opening Harbor (via tray icon or launching `harbor.exe`) while zero sessions exist automatically creates a fresh default terminal tab before/upon presentation.
   - Triggering **Quit Harbor** (from the tray menu or an explicit application quit command) directly terminates all running terminal sessions/Job Objects cleanly, instructs any attached frontend to close, removes the tray icon, and exits `harbor-server.exe` without an extra confirmation prompt.

5. **Single Attached GUI Window (v1):**
   - At most one `harbor.exe` GUI window is attached to a given `harbor-server.exe` instance at a time.
   - Launching `harbor.exe` automatically starts a sibling `harbor-server.exe` in the background if no server is listening on the instance's Named Pipe, waits for readiness, and attaches.
   - Launching `harbor.exe` or clicking the tray icon while a GUI window is already attached focuses and restores (if minimized) that existing window instead of creating a second window.
   - Reattaching to a server with existing tabs/panes restores the full tab bar, pane layout, titles, scrollback, and current screen contents.

6. **Local Windows Named Pipe IPC and Instance Isolation:**
   - Client and server communicate exclusively over a local Windows Named Pipe using a versioned framing protocol.
   - Pipe identity is scoped per Windows user in Installed mode, and additionally isolated by installation directory hash when `harbor.portable` exists beside the executables ([ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)), so Installed and Portable instances never interfere.

7. **Actionable Disconnect Handling:**
   - If `harbor-server.exe` exits unexpectedly or the IPC pipe breaks while `harbor.exe` is attached, `harbor.exe` does not freeze or silently swallow input; it presents an actionable disconnect state allowing the user to restart the server or exit the client.

8. **Packaging and Diagnostics Continuity:**
   - Both Windows MSI installer and Portable ZIP distributions (`installer/`, `justfile`) bundle `harbor.exe` and `harbor-server.exe` alongside the required ConPTY runtime assets ([ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)).
   - Bounded rolling logs, crash records, and `harbor --diagnostics` ([ADR 0113](../adr/0113-diagnostics-crash-reporting-and-release-readiness.md)) capture both client and server diagnostics without leaking terminal contents, clipboard data, or secrets.

## Solution

Harbor is split into two cooperating Windows executables sharing a versioned local IPC crate (`harbor-ipc` or equivalent workspace boundary):

- **`harbor-server.exe` (Background Daemon + Tray Host):** Runs headlessly without `wgpu` or `winit` windows. Hosts a single-instance Windows Named Pipe listener, an event loop driving `TabManager`, `Terminal` engines, `Pty` readers/writers, `config.toml` watching/reload, and a Win32 message-only window (`Shell_NotifyIconW`) for the system tray icon. When tray actions request opening the window or creating a tab while detached, the server spawns sibling `harbor.exe` (creating a default tab if none exist, or opening a new tab first); when a frontend is already attached, the server sends a focus-window or new-tab-and-focus notification over the active IPC connection.
- **`harbor.exe` (Thin Rendering & Input Client):** Keeps the `harbor-widget` / `wgpu` / `winit` runtime host, Windows backdrop/chrome, `harbor-app-ui` composition, and terminal GPU renderer. Instead of owning `TabManager` or `Terminal`/`Pty` directly, it maintains a client proxy synchronized via `Local IPC Transport`: sending input, resize geometry, application commands, and focus/detach notices to the server, while applying workspace topology updates, incremental terminal cell/cursor/selection snapshots, and host-side effects (clipboard requests, OSC 8 URLs, window titles, notices) locally.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Local IPC Transport | `harbor` ↔ `harbor-server` | Versioned framed messages over per-user / Portable-isolated Named Pipe | Handshake & protocol validation, attach/detach, focus handoff, workspace/tab/pane topology sync, terminal snapshots & incremental damage deltas, keyboard/pointer/IME/paste input, transactional resize sync, application commands, config updates, host effects, and shutdown commands |
| Server Session Runtime | `harbor-server` → `harbor-terminal`, `harbor-pty`, `harbor-app`, `harbor-config` | Validated attach/input/resize/command requests and reloadable `config.toml` | Authoritative `TabManager` state, ConPTY/Job Object lifecycle, VT parsing, coherent `TerminalUpdate` snapshots/acknowledgements, and clean termination of all sessions on Quit |
| System Tray Host | `harbor-server` → Win32 Shell (`Shell_NotifyIconW`) | Resident message loop in server process and current client attach status | Persistent tray icon (even at 0 sessions), click/double-click Open-or-Focus dispatch, context menu (Open/Focus Window, New Tab, Quit Harbor), and clean icon removal on server exit |
| Frontend Rendering Host | `harbor` → `harbor-widget`, `harbor-app-ui`, `harbor-terminal` renderer | Initial workspace snapshot, incremental `TerminalUpdate` deltas, and server connection liveness | Smooth `wgpu` rendering, single-window focus restoration, clean GPU/window teardown on detach/close, and actionable disconnect recovery UI if server pipe drops |

## End-to-End Tests

### Cold launch auto-starts server and attaches default tab
- **Given:** Neither `harbor-server.exe` nor `harbor.exe` is running.
- **When:** The user launches `harbor.exe`.
- **Then:** `harbor-server.exe` starts in the background, displays the Windows system tray icon, listens on the isolated Named Pipe, creates a default terminal tab, and `harbor.exe` attaches and renders an interactive shell prompt.

### Window close detaches frontend while terminal continues running
- **Given:** `harbor.exe` is attached with an active tab running a long-lived background process (e.g., outputting periodic lines or writing a marker file) and multiple tabs/splits.
- **When:** The user closes the `harbor.exe` window (`×`), waits, and then reopens Harbor via the system tray icon (or by launching `harbor.exe`).
- **Then:** `harbor.exe` exits and releases its window/GPU resources while `harbor-server.exe` and the tray icon remain alive; the background process continues producing output; reopening restores all tabs, splits, scrollback, and latest terminal output.

### Closing last tab detaches to tray and reopening creates a default tab
- **Given:** `harbor.exe` is attached with exactly one remaining tab.
- **When:** The user closes that last tab, observes the tray state, and later clicks the tray icon (or launches `harbor.exe`).
- **Then:** Closing the last tab detaches and exits `harbor.exe`, leaving `harbor-server.exe` resident in the tray with zero sessions; reopening attaches `harbor.exe` with a newly created default terminal tab.

### Duplicate launch or tray click focuses existing window
- **Given:** `harbor-server.exe` is running and `harbor.exe` is already attached (visible or minimized).
- **When:** The user launches `harbor.exe` again or clicks/activates the system tray icon.
- **Then:** No second GUI window is created; the existing `harbor.exe` window is restored (if minimized) and brought to the foreground.

### Tray Quit Harbor cleanly terminates server and sessions
- **Given:** `harbor-server.exe` is running with active terminal sessions and an attached `harbor.exe` window.
- **When:** The user selects **Quit Harbor** from the system tray context menu.
- **Then:** All child shell processes and Job Objects are terminated, the attached `harbor.exe` window exits cleanly, the system tray icon is removed, and `harbor-server.exe` exits with code 0.

### Installed and Portable instances stay isolated
- **Given:** An Installed Harbor instance and a Portable directory containing `harbor.portable` ([ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)) exist on the same user account.
- **When:** Both instances are launched concurrently.
- **Then:** Each uses a distinct Named Pipe derived from its mode/directory identity, runs its own `harbor-server.exe` and tray session independently, and closing or quitting one does not affect the other.

### Unexpected server exit surfaces actionable disconnect UI
- **Given:** `harbor.exe` is attached to `harbor-server.exe`.
- **When:** `harbor-server.exe` terminates unexpectedly while the window is open.
- **Then:** `harbor.exe` detects the broken pipe immediately, stops blocking on IPC, and renders an actionable disconnect state allowing the user to restart `harbor-server.exe` or exit `harbor.exe`.

## Decisions

- **Stateful server over PTY-only byte server:** `harbor-server.exe` owns full `Terminal` and `TabManager` state so reattaching restores exact grid/scrollback/pane layout without replaying raw byte streams. Source: [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md).
- **Resident tray daemon with explicit-quit-only exit:** `harbor-server.exe` owns the tray icon and stays alive even with zero sessions; closing the last tab returns to tray and only **Quit Harbor** exits the daemon. Source: [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md).
- **Single attached frontend window (v1):** One GUI window attaches per server instance; closing `×` detaches and exits `harbor.exe`, while duplicate launches focus the active window. Source: [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md).
- **Dual binaries over local Windows Named Pipe:** Separate `harbor.exe` and `harbor-server.exe` communicate over a local Named Pipe isolated per user and per Portable directory. Source: [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md).

### Confirmed Assumptions

The following low-risk defaults were presented during refinement and adopted unless overridden:
1. **Windows-first target:** Scope aligns with existing Windows ConPTY, DirectWrite, MSI, and Portable architecture.
2. **Sibling auto-start:** `harbor.exe` auto-spawns sibling `harbor-server.exe` from its own executable directory when no server pipe is active.
3. **Pipe isolation scheme:** Named Pipe names include a per-user scope and, when `harbor.portable` is present, a hash of the canonical executable directory.
4. **Unexpected disconnect UX:** `harbor.exe` presents a clear restart-server / exit UI rather than silently hanging or terminating without notice.
5. **Tray controls:** Left-click / double-click triggers Open/Focus Window; right-click menu provides Open/Focus Window, New Tab, and Quit Harbor.

## Test Plan

- **IPC Protocol & Pipe Tests:** Loopback Named Pipe unit/integration tests verifying handshake version mismatch rejection, Portable vs. Installed pipe name isolation, framing round-trips for topology/snapshots/deltas/input/resize, and single-client attachment conflict handling.
- **Headless Server Runtime Tests:** Integration tests driving `harbor-server` over IPC without a GPU window to verify PTY spawn, output streaming across detach/reattach, last-tab detach, auto-tab creation on reopen, config reload propagation, and Job Object cleanup on Quit.
- **Frontend Client Tests:** Tests verifying snapshot/delta consumption without local PTYs, disconnect state rendering on dropped pipe, and single-window focus/detach behavior.
- **Manual / Packaging Verification:** Verify MSI install/upgrade/uninstall and Portable ZIP runs cleanly launch `harbor.exe` + `harbor-server.exe`, display/clean up the tray icon, and export combined client/server logs via `harbor --diagnostics`.

## Out of Scope

- Attaching multiple simultaneous GUI windows (independent workspaces or mirrored multi-window views) to one `harbor-server.exe`.
- Remote network transport (TCP, TLS, SSH tunneling) or cross-host session attachment.
- Non-Windows operating systems (macOS/Linux daemonization or Unix domain sockets).
- Supporting mixed-version client/server compatibility beyond rejecting mismatched IPC protocol versions during handshake.
- Extra confirmation dialog when selecting **Quit Harbor** with active sessions (v1 exits directly).

## Future Evolution

- Multi-window frontend support (either independent per-window workspaces or shared session views).
- CLI subcommands on `harbor.exe` (e.g., listing background sessions, headless attach, scripted tab creation).
- Optional remote transport layer above the `harbor-ipc` framing boundary.
