# Client drag-resize throttling and release flush

**Ticket ID:** T0002
**Source:** [0084-multi-pane-drag-resize-scheduling.md](../../spec/0084-multi-pane-drag-resize-scheduling.md) (Issue `#381`, [ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0124](../../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0140](../../adr/0140-harbor-widget-layered-external-api-design.md))
**Status:** Done

## Goal

Expose explicit split-divider drag lifecycle signals from `SplitPane` and update `RemotePaneRegistry`'s resize planner so active drags throttle intermediate resize targets (`~50–65 ms`, latest-target wins), divider release/cancel flushes the final target immediately, discrete non-drag resizes dispatch immediately, and OS window resizes converge cleanly via a trailing timer without Win32 subclass hooks.

## Affected Surfaces

- `crates/harbor-widget/src/widgets/split_pane.rs` (drag start/end/cancel callbacks while preserving `on_ratio_commit` and existing API compatibility)
- `crates/harbor-app-ui/src/workspace.rs` (wire `SplitPane` drag lifecycle callbacks to `WorkspaceUiController`)
- `crates/harbor-app/src/workspace.rs` (track active divider-drag state and one-shot release-flush trigger)
- `src/remote_session/pane_registry.rs` (`plan_pane_resize` and `sync_pane_allocations`)
- `crates/harbor-widget/tests/split_pane.rs` and unit tests in `src/remote_session/pane_registry.rs`

## Approach

- Add optional drag-lifecycle callback(s) (e.g., start / end / cancel) on `SplitPane` firing on pointer `Down` on the divider, `Up` (left button), and `Cancel` / unmount, keeping `on_ratio_commit` and existing constructor signatures intact per [ADR 0140](../../adr/0140-harbor-widget-layered-external-api-design.md).
- Track active split-divider drag state and a pending release-flush flag in `WorkspaceUiController` (`crates/harbor-app/src/workspace.rs`) and wire them inside `build_pane_layout` (`crates/harbor-app-ui/src/workspace.rs`).
- Update `plan_pane_resize` and `sync_pane_allocations` in `src/remote_session/pane_registry.rs`:
  - **Initial allocation & discrete non-drag changes** (maximize, split/close pane, keyboard `Alt+Shift+Arrow`, scratchpad toggle): dispatch immediately without debounce.
  - **Active drag / continuous resize bursts** (active split-divider drag or repeated window resize events): coalesce with latest-target-wins and throttle dispatch to roughly a `50–65 ms` interval, returning a trailing convergence deadline so the latest target is never dropped.
  - **Split-divider release or cancel**: flush the final target size immediately without waiting for the remainder of the throttle interval.
  - **Return to last-sent size before deadline**: cancel the pending resize cleanly.
- Keep existing `ClientMessage::ResizePanes` and `PaneActionDto::SetSplitRatio` IPC messages unchanged.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0003 (E2E tests require client drag throttling and release flush).
- **Coordination risks:** Disjoint crates from T0001; no shared production files. Preserve `harbor-widget` layered external API contracts ([ADR 0140](../../adr/0140-harbor-widget-layered-external-api-design.md)) and existing `SplitPane` unit/integration tests.

## Acceptance

- [x] `SplitPane` reports drag start, release, and cancel (including unmount cleanup) without breaking `on_ratio_commit` or existing constructors.
- [x] During active split-divider dragging, `RemotePaneRegistry` throttles intermediate resize dispatches (`~50–65 ms`, latest-target wins) and flushes final pane dimensions immediately upon release/cancel.
- [x] Discrete non-drag resizes (initial allocation, maximize, split/close pane, keyboard split resize, scratchpad toggle) dispatch `ClientMessage::ResizePanes` immediately without debounce lag.
- [x] Rapid OS window resize bursts coalesce/throttle and converge to the final target via a trailing deadline without Win32 `WM_ENTERSIZEMOVE`/`WM_EXITSIZEMOVE` subclass hooks; returning to the last-sent size before the deadline cancels the pending send.
- [x] No IPC protocol fields are added and `PROTOCOL_VERSION` is unchanged.
- [x] Widget tests in `crates/harbor-widget/tests/split_pane.rs` and planner unit tests in `src/remote_session/pane_registry.rs` pass.

## Out of Scope

- Server-side `use_host_resize_scheduling` / `poll_pending_resizes` changes (handled in T0001).
- Win32 `WM_ENTERSIZEMOVE` / `WM_EXITSIZEMOVE` subclass hooks.
- Changing IPC wire contracts or bumping `PROTOCOL_VERSION`.
