# Agent and Long-Task Status Protocols with Attention Navigation

**Spec ID:** 0068
**Status:** Draft
**Date:** 2026-12-20
**Sources:** GitHub Issue #264 (`Agent and long-task status protocols (OSC 9;4, OSC 9/777, OSC 7501) with attention navigation`), [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md), [ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md)

## Requirements

- **OSC 9;4 progress indicators (Windows Terminal / ConEmu standard):**
  - Parse progress states `0` (hidden/remove), `1` (normal), `2` (error), `3` (indeterminate), and `4` (paused) with optional `0..=100` percentage. Consume-ignore malformed payloads and reset on `RIS` or session exit.
  - Surface progress as a compact `tab_rail` indicator and synchronize Windows taskbar progress (`ITaskbarList3::SetProgressState` / `SetProgressValue`) for the active pane.
- **OSC 9 and OSC 777 terminal notifications:**
  - Parse `OSC 9;<message>` (excluding `9;4;...`) and `OSC 777;notify;<title>;<body>`.
  - Preserve existing `OSC 777;harbor;...` (`ProjectEvent`) routing in `crates/harbor-terminal/src/parser/osc.rs`.
  - Validate payloads as bounded UTF-8 without control characters; consume-ignore malformed, oversized, or control-character payloads without truncation or injection.
  - Enforce bounded per-session and global notification rate limiting so noisy processes cannot flood UI or OS notification surfaces.
  - Reuse `harbor-server`'s existing `Shell_NotifyIconW` (`NIF_INFO`) system tray icon for OS notifications (supporting both MSI and portable ZIP builds per [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md) and detached windows per [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)):
    - When the frontend window is foreground and the originating pane is focused, suppress OS notifications and show only the in-window `NotificationCard` (non-modal, no focus theft per [ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md)).
    - When the window is backgrounded/detached or the originating pane is not focused, emit a rate-limited OS tray notification whose click wakes/focuses the originating pane.
- **OSC 7501 Program Status:**
  - Accept only the strict allowlist `OSC 7501;<state>[;<message>]` where `<state>` is `running`, `waiting_input`, `idle`, or `error`; consume-ignore unknown, malformed, oversized, or control-character payloads.
  - On `tab_rail`, surface `OSC 7501` status badges taking precedence over `OSC 133` exit-status badges ([ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md)); fall back to `OSC 133` when `OSC 7501` returns to `idle` or is cleared by `RIS`/session exit.
  - Roll up multi-pane tabs and tab groups by severity order: `waiting_input` > `error` > `running` > `idle`.
  - Surface terminal notifications/status messages via `NotificationCard` without stealing focus.
- **Attention state and `app.next-attention-pane` navigation:**
  - Mark a non-focused pane as requiring attention when it receives: `OSC 7501` `waiting_input` or `error`, an `OSC 9`/`OSC 777` notification, or `OSC 9;4` `error` (`2`) or `paused` (`4`).
  - Clear the pane's pending attention mark when the pane is focused or activated.
  - Register `app.next-attention-pane` with default shortcut `Ctrl+Shift+A` ([ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md)) to cycle pending-attention panes in tab-rail + pane order and auto-expand collapsed tab groups containing the target tab ([ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)).
- **Client-server IPC protocol v12:**
  - Bump `harbor-ipc` `PROTOCOL_VERSION` from `11` to `12` to synchronize per-pane/tab progress, program status, attention state, terminal notifications, and `NextAttentionPane` navigation across `harbor-server` and `harbor`.
- **User documentation:**
  - Update `docs/` to document supported OSC 9;4, OSC 9/777, and OSC 7501 sequences, notification routing/rate-limit behavior, taskbar progress, and the `app.next-attention-pane` (`Ctrl+Shift+A`) shortcut.

## Solution

Parse OSC 9;4, OSC 9, OSC 777;notify, and OSC 7501 inside the GPU-independent `harbor-terminal` core with strict bounded validation and `RIS`/exit reset; keep `harbor-server` authoritative for per-pane status, attention marks, severity rollups, bounded notification rate limiting, and `Shell_NotifyIconW` (`NIF_INFO`) delivery over `harbor-ipc` v12; render `tab_rail` badges/progress and non-focus-stealing `NotificationCard` notices in `harbor-app-ui`; and synchronize Windows taskbar `ITaskbarList3` progress and `app.next-attention-pane` (`Ctrl+Shift+A`) navigation in `harbor-app` / `harbor`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| OSC parsing & terminal state | `harbor-terminal` (`crates/harbor-terminal/src/parser/osc.rs`, `handlers.rs`, `types.rs`) | Completed bounded OSC payloads and `RIS`/session-exit lifecycle signals | Typed progress (`OSC 9;4`), notification (`OSC 9` / `OSC 777;notify` preserving `777;harbor;`), and program-status (`OSC 7501`) events/state with strict allowlist validation and clean reset |
| IPC v12 & server notification/attention host | `harbor-ipc` (`lib.rs`, `protocol.rs`) & `harbor-server` (`tray.rs`, workspace/runtime) | Per-session terminal events, focus/foreground state, `NextAttentionPane` requests | Versioned v12 snapshots/events carrying progress, program status, attention flags, notifications; severity rollup; bounded per-session/global rate limiting; `Shell_NotifyIconW` (`NIF_INFO`) delivery and click-to-focus routing |
| Tab rail & `NotificationCard` presentation | `harbor-app` (`tab_manager.rs`, `notifications.rs`) & `harbor-app-ui` (`tab_rail.rs`, `notifications.rs`) | Synchronized tab/group snapshots and notification payloads | `OSC 7501` status badges (precedence over `OSC 133`, fallback on `idle`/`RIS`, group rollup), compact `OSC 9;4` progress indicators, and non-focus-stealing `NotificationCard` notices |
| Taskbar progress & attention command | `harbor-app` (`command.rs`) & `harbor` host (`src/`) | Active-pane `OSC 9;4` progress and `Ctrl+Shift+A` / palette invocations | Windows `ITaskbarList3::SetProgressState` / `SetProgressValue` updates for the active pane, `app.next-attention-pane` dispatch cycling rail + pane order with collapsed-group auto-expansion and focus-clear |
| User documentation | `docs/` | Delivered protocol grammar, UI/tray behavior, and shortcut | Updated user documentation aligned with Issue #264 |

## End-to-End Tests

### OSC 9;4 progress in `tab_rail` and Windows taskbar
- **Given:** An active pane emits `OSC 9;4;1;45`, transitions to `OSC 9;4;3`, `OSC 9;4;4;60`, `OSC 9;4;2;80`, and finally `OSC 9;4;0` (or `RIS`).
- **When:** `harbor-server` processes the output and synchronizes snapshots to `harbor`.
- **Then:** The `tab_rail` compact indicator and Windows taskbar `ITaskbarList3` reflect normal (45%), indeterminate, paused (60%), error (80%), and hidden/cleared states respectively; when the pane is not focused, `error` (`2`) and `paused` (`4`) mark it as requiring attention.

### OSC 9 and OSC 777;notify coexistence, rate limiting, and routing
- **Given:** A session emits `OSC 777;harbor;...`, `OSC 9;<msg>`, `OSC 777;notify;<title>;<body>`, and a burst exceeding the rate limit, as well as malformed/control-character payloads.
- **When:** The terminal parses the stream while the frontend is (a) foreground with that pane focused, and (b) backgrounded/detached or focused on another pane.
- **Then:** `OSC 777;harbor;...` continues routing to `ProjectEvent`; malformed payloads are consume-ignored; burst notifications are capped by bounded per-session/global rate limiting; case (a) displays `NotificationCard` without OS tray toast or focus theft; case (b) emits a `Shell_NotifyIconW` (`NIF_INFO`) tray notification whose click wakes/focuses the originating pane.

### OSC 7501 precedence, `OSC 133` fallback, and severity rollup
- **Given:** A tab has an existing `OSC 133` exit-status badge, and one pane inside a multi-pane tab or tab group emits `OSC 7501;running`, then `waiting_input`, then `error`, and finally `idle` (or `RIS`).
- **When:** The tab rail renders the tab and parent group.
- **Then:** `OSC 7501` replaces the `OSC 133` badge while active; multi-pane and group rollups select the highest severity (`waiting_input` > `error` > `running` > `idle`); returning to `idle` or issuing `RIS` restores the `OSC 133` fallback.

### `app.next-attention-pane` (`Ctrl+Shift+A`) cycling and group expansion
- **Given:** Multiple non-focused panes across tabs—including a tab inside a collapsed tab group—are marked as requiring attention.
- **When:** The user invokes `app.next-attention-pane` (`Ctrl+Shift+A` or Command Palette).
- **Then:** Focus advances in tab-rail + pane order, auto-expands any collapsed tab group containing the target tab, clears that pane's pending attention mark upon focus, and repeats cleanly across remaining pending panes.

## Decisions

- **Choice:** Reuse `harbor-server`'s existing `Shell_NotifyIconW` (`NIF_INFO`) tray icon for OS notifications with foreground/focused suppression.
  - **Reason/source:** Confirmed by the user during refine; works in both MSI and portable ZIP builds ([ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)) and detached sessions ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)); recorded in [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md).
- **Choice:** Strict allowlist `OSC 7501;<state>[;<message>]` (`running` | `waiting_input` | `idle` | `error`), `tab_rail` precedence over `OSC 133` with `idle`/`RIS` fallback, and severity rollup `waiting_input` > `error` > `running` > `idle`.
  - **Reason/source:** Confirmed by the user during refine; preserves existing `OSC 133` contract ([ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md)); recorded in [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md).
- **Choice:** Drive both compact `tab_rail` indicators and Windows taskbar `ITaskbarList3` progress from `OSC 9;4`.
  - **Reason/source:** Confirmed by the user during refine; recorded in [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md).
- **Choice:** Trigger attention on non-focused panes for `OSC 7501` `waiting_input`/`error`, `OSC 9`/`OSC 777` notifications, and `OSC 9;4` `error`/`paused`; clear on focus; bind `app.next-attention-pane` to `Ctrl+Shift+A` cycling rail + pane order with collapsed-group auto-expansion.
  - **Reason/source:** Confirmed by the user during refine; `Ctrl+Shift+A` verified unused in `crates/harbor-app/src/command.rs`; recorded in [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md).
- **Choice:** Bump `harbor-ipc` `PROTOCOL_VERSION` from `11` to `12`.
  - **Reason/source:** Required to carry progress, program status, attention state, notifications, and navigation commands across `harbor-server` and `harbor` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)); recorded in [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md).

## Test Plan

- **Unit tests:**
  - `harbor-terminal`: OSC 9;4 states/percentages/malformed/reset, OSC 9 vs 9;4 disambiguation, OSC 777;notify vs `777;harbor;` coexistence, OSC 7501 allowlist/malformed/control-char/reset, state updates on `RIS`/exit.
  - `harbor-ipc` & `harbor-server`: v12 handshake and serialization roundtrips, severity rollup, attention mark/clear rules, bounded per-session and global notification rate limiting, foreground/focused vs background/detached routing decisions.
  - `harbor-app` & `harbor-app-ui`: `OSC 7501` precedence and `OSC 133` fallback, group rollup badges, `OSC 9;4` indicator rendering, `NotificationCard` display without focus theft, `app.next-attention-pane` cycling and collapsed-group expansion.
- **GPU/UI tests (when `tab_rail` or `NotificationCard` rendering changes):**
  `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`
- **Interactive Windows GUI verification evidence:** Manually verify `OSC 9;4` taskbar + `tab_rail` progress, `OSC 9`/`777` `NotificationCard` (foreground focused) and tray `NIF_INFO` balloon + click-to-focus (backgrounded/detached/unfocused), `OSC 7501` badges + `OSC 133` fallback, and `Ctrl+Shift+A` attention navigation including collapsed tab groups; record verification evidence as required by Issue #264.
- **Quality gates (from Issue #264 & repo baseline):**
  - `cargo fmt --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `python scripts/check_docs.py`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`

## Out of Scope

- Bundled proprietary AI chatbot UI inside the terminal (explicit non-goal in Issue #264).
- WinRT `ToastNotificationManager` / MSI-only AUMID registration.
- Arbitrary or key/value `OSC 7501` extension schemas outside `running` | `waiting_input` | `idle` | `error`.
