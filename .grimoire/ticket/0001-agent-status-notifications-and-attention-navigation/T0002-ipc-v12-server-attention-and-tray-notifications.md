# IPC v12, Server Attention Tracking, Rate Limiting, and Tray Notifications

**Ticket ID:** T0002
**Source:** [Spec 0068](../../spec/0068-agent-status-notifications-and-attention-navigation.md), [ADR 0127](../../adr/0127-agent-progress-status-notifications-and-attention-navigation.md), GitHub Issue #264
**Status:** Todo

## Goal

Synchronize per-pane/tab progress, `OSC 7501` program status, attention state, terminal notifications, and `NextAttentionPane` navigation across `harbor-ipc` (`PROTOCOL_VERSION` 11 → 12), implement bounded per-session/global notification rate limiting and severity rollup in `harbor-server`, and emit `Shell_NotifyIconW` (`NIF_INFO`) tray notifications with click-to-focus when the window is backgrounded/detached or the originating pane is unfocused.

## Affected Surfaces

- `crates/harbor-ipc/src/lib.rs` (`PROTOCOL_VERSION` `11 -> 12`)
- `crates/harbor-ipc/src/protocol.rs` (DTOs for progress, program status, attention flag, notifications, foreground/focus state, `NextAttentionPane`)
- `crates/harbor-server/src/tray.rs` (`Shell_NotifyIconW` `NIF_INFO` balloon notification dispatch and click-to-focus callback)
- `crates/harbor-server/src/` workspace/runtime session event handling, attention state, severity rollup, and bounded rate limiter
- Unit and roundtrip tests in `crates/harbor-ipc/` and `crates/harbor-server/`

## Approach

- Bump `PROTOCOL_VERSION` from `11` to `12` and extend handshake/snapshot/event DTOs cleanly for detach/reattach preservation ([ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
- Implement a parameterized, bounded notification rate limiter (both per-session and global limits) in `harbor-server` so bursts cannot flood UI or OS notification surfaces, with unit tests covering burst suppression and window reset.
- Track per-pane attention state: mark a non-focused pane when it receives `OSC 7501` `waiting_input` or `error`, an `OSC 9`/`OSC 777` notification, or `OSC 9;4` `error` (`2`) or `paused` (`4`); clear when the pane is focused/activated.
- Roll up `OSC 7501` status across multi-pane tabs and tab groups by severity (`waiting_input` > `error` > `running` > `idle`), falling back to `OSC 133` when `OSC 7501` is `idle` or absent.
- Route notifications based on window foreground and originating-pane focus:
  - Foreground + focused pane: suppress OS notification and forward to client for `NotificationCard`.
  - Backgrounded/detached or non-focused pane: emit rate-limited `Shell_NotifyIconW` (`NIF_INFO`) via the existing tray icon (preserving portable ZIP compatibility per [ADR 0057](../../adr/0057-windows-installation-and-portable-isolation.md)); clicking the notification (`NIN_BALLOONUSERCLICK`) wakes/focuses the originating pane and clears its attention mark.

## Dependencies and Coordination

- **Blocked by:** `T0001` (requires typed `harbor-terminal` events and state for OSC 9;4, OSC 9/777, and OSC 7501).
- **Blocks:** `T0003` and `T0004` (both consume IPC v12 DTOs and server-owned state).
- **Coordination risks:** Freeze IPC v12 DTO signatures before starting `T0003` and `T0004` in parallel.

## Acceptance

- [ ] `harbor-ipc` `PROTOCOL_VERSION` is `12`; handshake and serialization roundtrip tests cover all new progress, status, attention, notification, and navigation messages.
- [ ] Bounded per-session and global notification rate-limit unit tests verify burst capping and recovery after the rate window.
- [ ] Non-focused panes are marked requiring attention on `OSC 7501` `waiting_input`/`error`, `OSC 9`/`777` notifications, and `OSC 9;4` `error`/`paused`; focusing/activating clears the mark.
- [ ] Multi-pane and tab-group rollups honor `waiting_input` > `error` > `running` > `idle` with `OSC 133` fallback when `OSC 7501` is `idle` or cleared.
- [ ] Routing suppresses OS tray notifications when foreground and focused, and emits `Shell_NotifyIconW` (`NIF_INFO`) when backgrounded/detached or unfocused, with balloon click waking/focusing the originating pane.

## Out of Scope

- WinRT `ToastNotificationManager` / MSI-only AUMID registration.
- UI widget layout (`tab_rail`, `NotificationCard`) and taskbar `ITaskbarList3` rendering (owned by `T0003`).
- `app.next-attention-pane` keybinding/command registration and docs (owned by `T0004`).
