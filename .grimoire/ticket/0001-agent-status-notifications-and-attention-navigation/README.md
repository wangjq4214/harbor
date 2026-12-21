# Agent Status, Notifications, and Attention Navigation

**Source:** [Spec 0068](../../spec/0068-agent-status-notifications-and-attention-navigation.md), [ADR 0127](../../adr/0127-agent-progress-status-notifications-and-attention-navigation.md), GitHub Issue #264
**Ticket folder:** `.grimoire/ticket/0001-agent-status-notifications-and-attention-navigation/`

## Overview

Deliver end-to-end progress indicators (`OSC 9;4`), bounded terminal notifications (`OSC 9` / `OSC 777;notify`, coexisting with `OSC 777;harbor;`), strict-allowlist program status (`OSC 7501` with `OSC 133` fallback), server-owned tray notifications (`Shell_NotifyIconW` / `NIF_INFO`), `tab_rail` badges/progress, `NotificationCard` notices, Windows taskbar `ITaskbarList3` progress, and `app.next-attention-pane` (`Ctrl+Shift+A`) navigation. No bundled proprietary AI chatbot UI.

## Delivery Surfaces

- **Terminal core (`harbor-terminal`):** `parser/osc.rs`, `parser/handlers.rs`, `types.rs`, session state, `RIS`/exit reset, unit tests.
- **IPC & daemon (`harbor-ipc`, `harbor-server`):** `PROTOCOL_VERSION` 11 → 12, snapshots/events, attention tracking, severity rollup, bounded per-session/global notification rate limiting, `tray.rs` `NIF_INFO` delivery and click-to-focus.
- **App state & UI (`harbor-app`, `harbor-app-ui`):** `tab_manager.rs`, `tab_rail.rs`, `notifications.rs`, `command.rs`, UI/widget tests.
- **Windows client host (`src/`):** `ITaskbarList3` taskbar progress sync, foreground/focus reporting, `NextAttentionPane` dispatch.
- **Documentation & verification:** `docs/`, interactive Windows GUI verification evidence, Issue #264 quality gates.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Server attention tracking, rate limiting, and IPC v12 payloads require `harbor-terminal`'s typed events and state model |
| T0002 | T0003 | `tab_rail` badges/progress, `NotificationCard`, and taskbar `ITaskbarList3` consume synchronized IPC v12 snapshots/events |
| T0002 | T0004 | `app.next-attention-pane` dispatches over IPC v12 and consumes server-tracked attention order and clear semantics |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0003, T0004 | Shared files in `harbor-app` and `src/` | T0003 and T0004 can run in parallel after T0002 once IPC v12 types are fixed; coordinate edits in `crates/harbor-app/` and `src/` (command dispatch vs taskbar/notification handling). T0004 owns final `docs/`, interactive GUI verification, and full Issue #264 gates. |

## Recommended Order

1. `T0001` — terminal parsing, state, and unit tests.
2. `T0002` — IPC v12, server attention/rollup, rate limiting, and tray `NIF_INFO` notifications.
3. `T0003` and `T0004` (sequentially `T0003 → T0004` or parallel-with-coordination on `harbor-app`/`src/`); close out docs, interactive GUI verification, and full quality gates in `T0004`.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-osc-status-progress-and-notification-parsing.md](./T0001-osc-status-progress-and-notification-parsing.md) | `harbor-terminal` parsing, validation, state, and unit tests for OSC 9;4, OSC 9, OSC 777;notify, and OSC 7501 |
| T0002 | [T0002-ipc-v12-server-attention-and-tray-notifications.md](./T0002-ipc-v12-server-attention-and-tray-notifications.md) | `harbor-ipc` v12, server attention tracking & rollup, bounded rate limiting, and `Shell_NotifyIconW` (`NIF_INFO`) tray notifications |
| T0003 | [T0003-tab-rail-badges-progress-notification-card-and-taskbar.md](./T0003-tab-rail-badges-progress-notification-card-and-taskbar.md) | `tab_rail` OSC 7501 badges & OSC 9;4 progress, `NotificationCard` notices, and Windows taskbar `ITaskbarList3` sync |
| T0004 | [T0004-next-attention-pane-command-docs-and-gui-verification.md](./T0004-next-attention-pane-command-docs-and-gui-verification.md) | `app.next-attention-pane` (`Ctrl+Shift+A`) command, `docs/` updates, interactive Windows GUI verification, and Issue #264 quality gates |
