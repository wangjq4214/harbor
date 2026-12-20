# Tab Rail Badges, Progress Indicator, NotificationCard, and Taskbar Progress

**Ticket ID:** T0003
**Source:** [Spec 0068](../../spec/0068-agent-status-notifications-and-attention-navigation.md), [ADR 0127](../../adr/0127-agent-progress-status-notifications-and-attention-navigation.md), GitHub Issue #264
**Status:** Todo

## Goal

Surface `OSC 7501` program-status badges (with `OSC 133` fallback and group rollup) and compact `OSC 9;4` progress indicators in `tab_rail`, display terminal notifications via non-focus-stealing `NotificationCard` notices, and synchronize active-pane `OSC 9;4` progress to the Windows taskbar via `ITaskbarList3`.

## Affected Surfaces

- `crates/harbor-app/src/tab_manager.rs` (tab/group snapshot fields for progress, program status, attention)
- `crates/harbor-app/src/notifications.rs` (terminal notification source/dedup/expiry integration alongside `ConfigurationNotices`)
- `crates/harbor-app-ui/src/tab_rail.rs` (status badges, severity rollup display, compact progress bar, attention indicator)
- `crates/harbor-app-ui/src/notifications.rs` (`NotificationCard` presentation using `view!`, non-modal, no focus theft per [ADR 0063](../../adr/0063-root-composable-escape-and-quiet-configuration-notices.md) and [ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md))
- `src/` (Windows `ITaskbarList3::SetProgressState` / `SetProgressValue` sync for active pane, clearing on detach/close/`OSC 9;4;0`/`RIS`)
- Unit and GPU/UI tests in `crates/harbor-app/` and `crates/harbor-app-ui/`

## Approach

- Render `OSC 7501` status badges in `tab_rail` taking precedence over `OSC 133` exit-status badges ([ADR 0119](../../adr/0119-shell-integration-command-anchors-and-workflows.md)); fall back to `OSC 133` when `OSC 7501` returns to `idle` or is cleared by `RIS`/session exit.
- Render rolled-up severity badges on tab groups (`waiting_input` > `error` > `running` > `idle`) and compact/expanded `tab_rail` rows, plus an attention marker for pending-attention panes.
- Render a compact `OSC 9;4` progress/status indicator in `tab_rail` for states `1` (normal), `2` (error), `3` (indeterminate), and `4` (paused), hidden on state `0`/unset.
- Present foreground terminal notifications/status messages via the existing `NotificationCard` pattern without stealing focus.
- Synchronize active-pane `OSC 9;4` progress to the main window's Windows taskbar button using `ITaskbarList3` (`TBPF_NOPROGRESS`, `TBPF_NORMAL`, `TBPF_ERROR`, `TBPF_INDETERMINATE`, `TBPF_PAUSED` and `SetProgressValue`), gracefully ignoring taskbar COM unavailability.

## Dependencies and Coordination

- **Blocked by:** `T0002` (requires IPC v12 DTOs and server-authoritative status/progress/attention snapshots).
- **Blocks:** None directly (contributes UI surface required before `T0004` interactive GUI verification).
- **Coordination risks:** Shares `crates/harbor-app/` and `src/` with `T0004`; keep command registry and `NextAttentionPane` dispatch strictly in `T0004`.

## Acceptance

- [ ] `tab_rail` renders `OSC 7501` badges overriding `OSC 133`, falls back to `OSC 133` on `idle`/`RIS`, and displays rolled-up severity on multi-pane tabs and tab groups.
- [ ] `tab_rail` displays a compact `OSC 9;4` progress indicator for states `1..=4` and hides it for `0`/cleared.
- [ ] Terminal notifications render in `NotificationCard` without stealing keyboard focus or disrupting active terminal input.
- [ ] Windows taskbar `ITaskbarList3` mirrors the active pane's `OSC 9;4` state and percentage and clears cleanly on `0`, `RIS`, or tab switch to a pane without progress.
- [ ] Unit tests and scoped GPU tests (`$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`) pass for changed UI paths.

## Out of Scope

- `app.next-attention-pane` command/keybinding registration and collapsed-group jump navigation (owned by `T0004`).
- Bundled proprietary AI chatbot UI.
