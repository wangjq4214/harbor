# Server-Owned Windows System Tray Host

**Ticket ID:** T0003
**Source:** [Spec 0061](../../spec/0061-client-server-architecture-and-system-tray.md); [ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md)
**Status:** Todo

## Goal

Add the resident Windows notification area (system tray) icon and context menu inside `harbor-server.exe`, keeping the icon visible even with zero sessions, opening or focusing `harbor.exe` on interaction, supporting **New Tab**, and performing clean server/session teardown on **Quit Harbor**.

## Affected Surfaces

- `harbor-server` Win32 message-only window and tray module (`Shell_NotifyIconW`, `TrackPopupMenuEx`, taskbar recreation `TaskbarCreated` handling)
- `harbor-server` event loop integration (bridging Win32 tray messages with the IPC/session coordinator)
- Application icon resource embedding/loading for `harbor-server.exe`

## Approach

- Host a lightweight Win32 hidden/message-only window on a dedicated UI/message thread (or integrated message pump) in `harbor-server.exe` to register the tray icon via `Shell_NotifyIconW` and re-register on `TaskbarCreated` (Explorer restart).
- Handle left-click and double-click to execute **Open / Focus Window**: if a frontend is currently attached, send the IPC focus/restore command; if detached, spawn sibling `harbor.exe` (and ensure a default tab exists on attach).
- Provide a right-click context menu with **Open / Focus Window**, **New Tab** (creates a new tab in the server, then opens or focuses `harbor.exe`), and **Quit Harbor** (directly cleans up all sessions, closes any attached client, removes the tray icon with `NIM_DELETE`, and exits the server).
- Ensure the tray icon remains visible even when 0 tabs/sessions exist and is reliably removed on graceful exit.

## Dependencies and Coordination

- **Blocked by:** T0002 (requires running `harbor-server` event loop, session manager, and client attach/focus hooks).
- **Blocks:** T0005 (E2E acceptance and packaging require working tray lifecycle).
- **Coordination risks:** Runs in parallel with T0004; coordinate exact sibling `harbor.exe` spawn flags/env (if any) and IPC focus/new-tab message expectations established in T0001/T0002.

## Acceptance

- [ ] Starting `harbor-server.exe` displays the Harbor system tray icon in the Windows notification area, and the icon persists when 0 sessions remain and after `harbor.exe` closes.
- [ ] Left-clicking / double-clicking the tray icon or selecting **Open / Focus Window** spawns sibling `harbor.exe` when detached or sends a focus/restore signal when already attached.
- [ ] Selecting **New Tab** creates a new terminal tab and opens/focuses `harbor.exe`.
- [ ] Selecting **Quit Harbor** terminates all active sessions, closes any attached `harbor.exe`, removes the tray icon (`NIM_DELETE`), and exits `harbor-server.exe` with exit code 0.
- [ ] Explorer restart (`TaskbarCreated`) re-registers the tray icon cleanly without duplicating icons.

## Out of Scope

- Adding confirmation dialogs before **Quit Harbor** when sessions are running (explicitly excluded for v1).
- Per-tab submenu listing or dynamic session previews in the tray menu.
