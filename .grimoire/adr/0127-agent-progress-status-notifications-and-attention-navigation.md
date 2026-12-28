# Agent Progress, Program Status, Notifications, and Attention Navigation

**Status:** Active
**Date:** 2026-12-20
**Applies to:** `crates/harbor-terminal/src/parser/osc9.rs`, `crates/harbor-terminal/src/parser/osc7501.rs`, `crates/harbor-server/src/tray.rs`, `src/taskbar.rs`
**Enforced by:** `crates/harbor-terminal/src/parser/osc_action_tests.rs`, `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-app-ui/src/workspace/tests/tabs.rs`
**Revisit when:** OS notifications migrate from Shell_NotifyIconW to MSI-registered ToastNotificationManager or OSC 7501 expands beyond its strict allowlist.
**Extended by:** [ADR 0128](./0128-osc99-working-directory-and-active-pane-inheritance.md) (additionally reserves `OSC 9;9;...` for working-directory reporting so malformed `9;9;...` never falls back to `OSC 9` notifications).
**Amended by:** [ADR 0141](./0141-harbor-terminal-layered-external-api-design.md) (moved `OSC 777;harbor;` `ProjectRecognition` out of `harbor-terminal` into `harbor-server` via host-neutral `TerminalOutputEvent::Osc777Extension`).

## Context

GitHub Issue [#264](https://github.com/wangjq4214/harbor/issues/264) introduces first-class progress indicators, notifications, program-status reporting, and attention navigation for long-running tasks and parallel AI coding agents (e.g., Claude Code, Codex, OpenCode, pi).

Harbor already has:
- GPU-independent VT/OSC parsing in `harbor-terminal` ([ADR 0045](./0045-gpu-independent-terminal-core-boundary.md)), where `OSC 777` already routes `harbor;` prefixes to `ProjectEvent` (`crates/harbor-terminal/src/parser/osc.rs`).
- Primary-buffer `OSC 133` exit-status badges in `tab_rail` ([ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md)).
- A resident `harbor-server.exe` owning PTYs, terminal state, tab/pane topology, and the Windows system tray icon (`Shell_NotifyIconW`), communicating with the thin `harbor.exe` client over `harbor-ipc` ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)).
- Portable ZIP isolation (`harbor.portable`) requiring zero installer-only registration ([ADR 0057](./0057-windows-installation-and-portable-isolation.md)).
- Non-modal, non-focus-stealing `NotificationCard` presentation ([ADR 0063](./0063-root-composable-escape-and-quiet-configuration-notices.md)), centralized `AppCommand` keybindings ([ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md)), and collapsible vertical tab groups ([ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md)).

## Decision

1. **Reuse `harbor-server` system tray (`Shell_NotifyIconW` / `NIF_INFO`) for OS notifications:** Emit rate-limited OS notifications through the existing tray icon so notifications work identically in MSI and portable ZIP builds ([ADR 0057](./0057-windows-installation-and-portable-isolation.md)) and while the frontend window is closed/detached ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)). When the frontend window is foreground and the originating pane is focused, suppress OS notifications and display only the in-window `NotificationCard`. When the window is backgrounded/detached or the originating pane is not focused, deliver an OS notification via the tray icon whose click wakes/focuses the originating pane.
2. **Protocol grammar, coexistence, and bounded validation:**
   - **OSC 9;4** (Windows Terminal / ConEmu standard): support states `0` (hidden/remove), `1` (normal), `2` (error), `3` (indeterminate), and `4` (paused) with optional `0..=100` percentage. Drive both a compact `tab_rail` progress/status indicator and Windows taskbar progress (`ITaskbarList3::SetProgressState` / `SetProgressValue`) for the active pane.
   - **OSC 9 / OSC 777 notifications:** support `OSC 9;<message>` (excluding `9;4;...`) and `OSC 777;notify;<title>;<body>` while preserving existing `OSC 777;harbor;...` `ProjectEvent` routing. Apply bounded payload validation (consume-ignore malformed, oversized, or control-character payloads) and bounded per-session/global rate limiting.
   - **OSC 7501 Program Status:** accept a strict allowlist `OSC 7501;<state>[;<message>]` where `<state>` is `running`, `waiting_input`, `idle`, or `error` (consume-ignore unknown, malformed, or control-character payloads). On `tab_rail`, explicit `OSC 7501` takes precedence over `OSC 133` exit-status badges and falls back to `OSC 133` when `OSC 7501` returns to `idle` or is cleared by `RIS`/session exit. Multi-pane tabs and tab groups roll up status by severity (`waiting_input` > `error` > `running` > `idle`).
3. **Attention semantics and `app.next-attention-pane` navigation:** Mark a non-focused pane as requiring attention when it receives `OSC 7501` `waiting_input` or `error`, an `OSC 9`/`OSC 777` notification, or `OSC 9;4` `error` (`2`) or `paused` (`4`). Clear the pane's pending attention mark when focused/activated. Register `app.next-attention-pane` with default shortcut `Ctrl+Shift+A` ([ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md)) to cycle pending-attention panes in tab-rail + pane order and auto-expand collapsed tab groups containing the target tab ([ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md)).
4. **IPC protocol v12:** Bump `harbor-ipc` `PROTOCOL_VERSION` from `11` to `12` ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)) to synchronize per-pane/tab progress, program status, attention state, terminal notifications, and `NextAttentionPane` navigation across `harbor-server` and `harbor`.
5. **Non-goal:** Do not bundle a proprietary AI chatbot UI inside the terminal.

## Alternatives Rejected

- **WinRT `ToastNotificationManager` requiring MSI AUMID registration:** Rejected in favor of the existing `Shell_NotifyIconW` (`NIF_INFO`) tray icon so portable ZIP builds and detached daemon sessions share one uniform notification mechanism without installer-only registration.
- **Unrestricted or key/value `OSC 7501` extension schema:** Rejected in favor of the strict `running`/`waiting_input`/`idle`/`error` allowlist to keep untrusted terminal metadata parsing bounded and unambiguous.
- **Omitting Windows taskbar `ITaskbarList3` progress or attention navigation shortcut:** Rejected so active-pane progress remains visible outside the tab rail and users can jump directly between attention-seeking agent panes via `Ctrl+Shift+A`.
- **In-window-only notifications:** Rejected because detached or backgrounded long-running tasks and parallel agents need OS-level delivery through the resident tray daemon.

## Consequences

- Long-running builds and parallel AI coding agents surface progress, status, and attention across `tab_rail`, `NotificationCard`, the Windows taskbar, and the resident system tray without adding proprietary chatbot chrome.
- `harbor-ipc` `PROTOCOL_VERSION` advances `11 -> 12`, keeping `harbor-server` authoritative for progress, status, attention, and rate-limited tray notifications across GUI detach/reattach.
- Existing `OSC 777;harbor;...` project events and `OSC 133` exit-status badges remain intact, with `OSC 133` acting as the fallback whenever `OSC 7501` is `idle` or cleared.
