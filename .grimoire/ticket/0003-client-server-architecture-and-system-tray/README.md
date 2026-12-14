# Client-Server Architecture and Resident System Tray

**Source:** [Spec 0061](../../spec/0061-client-server-architecture-and-system-tray.md); [ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md)
**Ticket folder:** `.grimoire/ticket/0003-client-server-architecture-and-system-tray/`

## Overview

Split Harbor into a stateful resident Windows background daemon (`harbor-server.exe`) and a thin rendering/input frontend (`harbor.exe`) communicating over a local Windows Named Pipe. Closing the frontend window or the last tab detaches `harbor.exe` to release GPU/window resources while keeping background sessions and the server-owned Windows system tray icon alive until explicit **Quit Harbor**.

## Delivery Surfaces

- **IPC & Transport Crate:** New workspace crate (`crates/harbor-ipc` or equivalent) for Named Pipe addressing (Installed per-user vs. Portable directory-hash isolation), protocol handshake, and framed messages.
- **Server Daemon (`harbor-server.exe`):** Headless daemon hosting `TabManager`, `Terminal`, `Pty`/Job Objects, `config.toml` watch/reload, single-client attach/detach lifecycle, and Win32 system tray icon (`Shell_NotifyIconW`).
- **Frontend Client (`harbor.exe`):** Refactored `src/shell.rs`, `src/tab_coordinator.rs`, and `src/main.rs` operating as a thin GPU/widget client proxy with sibling server auto-start, single-window focus handoff, detach-on-close, and actionable disconnect recovery UI.
- **Packaging & Diagnostics:** `installer/`, Portable ZIP build scripts, `justfile`, bounded logging, and `harbor --diagnostics` (`src/diagnostics.rs`).

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Server IPC listener, handshake, and workspace/terminal message dispatch require the `harbor-ipc` protocol and Named Pipe transport |
| T0001 | T0004 | Frontend client proxy requires the shared IPC message definitions, snapshot/delta codecs, and pipe client transport |
| T0002 | T0003 | System tray actions (Open/Focus Window, New Tab, Quit Harbor) hook directly into the running server event loop and session/client attach state |
| T0002 | T0004 | Frontend integration tests and end-to-end attach/detach/reattach behavior require a functioning `harbor-server.exe` daemon |
| T0003 | T0005 | Packaging and Windows E2E acceptance require server-owned system tray behavior to be implemented |
| T0004 | T0005 | Packaging and Windows E2E acceptance require the refactored `harbor.exe` client and disconnect UI to be implemented |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0003, T0004 | Shared focus / new-tab / quit signaling semantics between server tray and attached frontend | Freeze message schemas in T0001 and server attach/control hooks in T0002 before parallel execution of T0003 and T0004 |
| T0002, T0004 | Terminal snapshot/damage serialization vs. `harbor-terminal` incremental acknowledgement invariants (`ADR 0045` / `ADR 0094`) | Keep acknowledgement tied to exact server-issued update IDs/generations so skipped or dropped client frames never lose pending damage |
| T0004, T0005 | Shared edits in `src/diagnostics.rs` and `Cargo.toml` | T0004 keeps client startup/runtime changes focused; T0005 adds combined client+server bundle collection and installer/justfile rules |

## Recommended Order

1. `T0001` (Local IPC protocol and Named Pipe transport)
2. `T0002` (`harbor-server.exe` daemon and stateful session runtime)
3. `T0003` (`harbor-server.exe` Windows system tray host) and `T0004` (`harbor.exe` IPC client & window lifecycle) — can run in parallel once `T0002` is verified
4. `T0005` (MSI/Portable packaging, unified diagnostics, and Windows E2E acceptance)

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-local-ipc-protocol-and-named-pipe-transport.md](./T0001-local-ipc-protocol-and-named-pipe-transport.md) | Versioned local Windows Named Pipe transport, Portable/Installed isolation, and IPC protocol messages |
| T0002 | [T0002-harbor-server-daemon-and-session-runtime.md](./T0002-harbor-server-daemon-and-session-runtime.md) | Headless `harbor-server.exe` owning PTYs, `Terminal`, `TabManager`, config reload, and attach/detach lifecycle |
| T0003 | [T0003-server-windows-system-tray-host.md](./T0003-server-windows-system-tray-host.md) | Resident Windows tray icon and menu in `harbor-server.exe` even at 0 sessions |
| T0004 | [T0004-harbor-frontend-ipc-client-and-window-lifecycle.md](./T0004-harbor-frontend-ipc-client-and-window-lifecycle.md) | Thin `harbor.exe` rendering client with auto-start, focus handoff, detach-on-close, and disconnect UI |
| T0005 | [T0005-packaging-diagnostics-and-end-to-end-acceptance.md](./T0005-packaging-diagnostics-and-end-to-end-acceptance.md) | Dual-binary MSI/Portable packaging, combined client/server diagnostics, and Spec 0061 E2E acceptance |
