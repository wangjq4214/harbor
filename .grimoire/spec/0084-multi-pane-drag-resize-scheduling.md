# Multi-Pane Drag-Resize Throttling and Scheduling

**Spec ID:** 0084
**Status:** Draft
**Date:** 2026-12-25
**Sources:** [Issue #381](https://github.com/wangjq4214/harbor/issues/381), [Issue #275](https://github.com/wangjq4214/harbor/issues/275) (Phase 3 / `M7`), [Spec 0083](./0083-primary-buffer-resize-reflow-optimization.md) (complements `#377`), [ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0095](../adr/0095-event-driven-resize-barrier-and-shared-reader-dispatch.md), [ADR 0096](../adr/0096-bounded-multi-tab-resize-scheduling.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0140](../adr/0140-harbor-widget-layered-external-api-design.md)

## Requirements

1. **Client-side drag-resize throttling, release flush, and immediate discrete resizes:**
   - During active dragging (split-divider drag or continuous window resizing), coalesce intermediate resize targets using latest-target-wins semantics and throttle dispatches to roughly a `50–65 ms` interval so terminals follow drag motion periodically without flooding the server with redundant resizes.
   - On split-divider drag release or cancel, flush the final target size immediately without waiting for the remainder of the throttle window.
   - Non-drag discrete resize operations (initial pane allocation, window maximize, split/close pane, keyboard split resize via `Alt+Shift+Arrow`, and scratchpad toggle) dispatch immediately without waiting for debounce.
   - Dragging away from and returning to the last-sent size before a pending target is dispatched cancels the redundant pending resize.

2. **OS window resize convergence without Win32 subclass hooks:**
   - Use client-side throttling plus a trailing convergence timer for OS window resizes so the final window dimensions converge cleanly without dropping updates or introducing platform-specific Win32 `WM_ENTERSIZEMOVE`/`WM_EXITSIZEMOVE` subclass hooks.
   - Use explicit drag start/end/cancel signals from `SplitPane` (`crates/harbor-widget/src/widgets/split_pane.rs`) for divider drags while preserving existing widget API compatibility ([ADR 0140](../adr/0140-harbor-widget-layered-external-api-design.md)).

3. **Server-side host-driven bounded and prioritized multi-pane resize scheduling:**
   - Enable `Terminal::use_host_resize_scheduling()` on all server sessions created in `crates/harbor-server/src/workspace/session.rs`.
   - `ServerWorkspace::resize_panes` (`crates/harbor-server/src/workspace/commands.rs`) publishes latest target dimensions via `Terminal::request_resize` without synchronously executing all geometry/reflow/PTY transactions inside a single server loop turn.
   - Replace the unordered `HashMap` sweep in `ServerWorkspace::poll_pending_resizes` with a bounded, priority-ordered scheduler:
     1. Focused pane (including the expanded scratchpad session when active/focused).
     2. Other visible panes in the active tab.
     3. Background tab panes advanced with fair round-robin ordering.
   - Admit at most `1` ready resize commit per server loop turn and surface a short server-loop wake timeout whenever additional sessions remain `ReadyToCommit` so secondary and background panes converge promptly without starving client input or PTY output handling.

4. **Ordering, intent separation, and atomic configuration guarantees:**
   - Preserve [ADR 0095](../adr/0095-event-driven-resize-barrier-and-shared-reader-dispatch.md) epoch-qualified reader barrier and ordered byte dispatch (pre-ACK bytes parse under old geometry; post-ACK bytes parse under committed new geometry; timeouts/errors release the reader).
   - Preserve [ADR 0096](../adr/0096-bounded-multi-tab-resize-scheduling.md) separation between latest requested intent and per-pane/per-tab committed geometry so superseded targets never overwrite newer intent (including returning to a prior size) and partial progress is not reported as complete.
   - Preserve [ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md) atomic configuration/font reload boundaries (ordinary scheduling yields to configuration-owned barriers).

5. **IPC protocol compatibility:**
   - Reuse the existing `ClientMessage::ResizePanes(Vec<PaneResizeDto>)` and `PaneActionDto::SetSplitRatio` contracts ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)).
   - Do not add IPC fields or bump `PROTOCOL_VERSION`.

6. **Multi-pane verification coverage:**
   - Add automated tests verifying client coalescing/throttling and release flush, discrete immediate dispatch, server focused-pane priority, bounded per-turn commits, background convergence, ordered PTY byte/barrier guarantees during concurrent output, and zero dropped final updates.

## Solution

Split the work across existing client and server boundaries without changing the IPC wire protocol or introducing worker-thread reflow:

1. **Client drag lifecycle & resize planner (`harbor-widget`, `harbor-app`, `harbor-app-ui`, `src/remote_session/pane_registry.rs`):**
   - Extend `SplitPane` with explicit drag lifecycle notification callbacks (start / end / cancel) alongside `on_ratio_commit`.
   - Thread active divider-drag state and a one-shot release-flush trigger through `harbor-app-ui/src/workspace.rs` and `harbor-app/src/workspace.rs` into `RemotePaneRegistry::sync_pane_allocations`.
   - Update `plan_pane_resize` in `src/remote_session/pane_registry.rs` to distinguish:
     - Active divider drag or ongoing continuous resize bursts: periodic throttle (`~50–65 ms`, latest-target wins) plus trailing convergence deadline.
     - Divider release/cancel: immediate flush of the latest target size.
     - Discrete non-drag changes (initial size, maximize, split/close, keyboard split resize, scratchpad toggle): immediate dispatch with no debounce wait.

2. **Server host-driven resize scheduling (`crates/harbor-server/src/workspace/session.rs`, `commands.rs`, `workspace.rs`, `runtime.rs`):**
   - Call `terminal.use_host_resize_scheduling()` when constructing each server session terminal in `spawn_session_with_profile`.
   - Change `ServerWorkspace::resize_panes` to call `session.terminal.request_resize(target)` for each `PaneResizeDto`, recording latest intent without blocking the turn on synchronous `resize_if_changed` reflow/PTY calls.
   - Track round-robin progress for background tabs in `ServerWorkspace` and update `poll_pending_resizes` to drain PTY output / advance at most `1` `ReadyToCommit` session per server loop turn in strict priority order (focused pane / active scratchpad → remaining active-tab visible panes → background tabs round-robin).
   - Update `ServerWorkspace::earliest_deadline` and the `runtime.rs` loop timeout so pending `ReadyToCommit` sessions wake the loop promptly without starving `ClientMessage` or `PtyOutput` handling.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Split-divider drag lifecycle | `harbor-widget::SplitPane` → `harbor-app-ui::workspace` / `harbor-app::WorkspaceUiController` → `src/remote_session/pane_registry.rs` | Pointer `Down` / `Move` / `Up` / `Cancel` events on the split gutter | Active-drag flag and immediate release/cancel flush trigger alongside existing `on_ratio_commit` |
| Client resize dispatch | `src/remote_session/pane_registry.rs` → `ClientMessage::ResizePanes` | Pane allocations, viewport metrics, drag state, and `now: Instant` | Coalesced/throttled `PaneResizeDto` batches (immediate on discrete change or divider release) and earliest trailing wake deadline; no protocol changes |
| Server resize scheduling | `crates/harbor-server/src/runtime.rs` + `workspace/{session,commands}.rs` → `harbor-terminal::Terminal` | `use_host_resize_scheduling()`, `request_resize(target)`, `resize_status()`, `advance_resize()`, `drain_pty()` | Intent-only ingestion on `ResizePanes`, bounded priority-ordered commits (`≤ 1` ready commit per turn), prompt loop wakeup, and preserved ADR 0095/0096/0059 invariants |

## End-to-End Tests

### Active split-divider drag throttles intermediate updates and flushes immediately on release
- **Given:** A tab split into two panes with an attached client.
- **When:** The user presses and continuously drags the `SplitPane` divider across multiple positions over several hundred milliseconds, then releases the pointer.
- **Then:** Intermediate resize updates are coalesced and throttled (latest-target wins, not sent for every pointer move); on release, the final pane sizes and split ratio flush immediately without waiting for a trailing debounce timer, and both panes converge to the final geometry.

### Discrete non-drag resizes dispatch immediately
- **Given:** An active multi-pane workspace with idle drag state.
- **When:** A discrete layout change occurs (initial allocation, window maximize, split/close pane, keyboard `Alt+Shift+Arrow` resize, or scratchpad toggle).
- **Then:** `ClientMessage::ResizePanes` is emitted immediately without waiting for a `50–65 ms` debounce window.

### Continuous window resize coalesces and converges without dropped updates
- **Given:** A window hosting multiple visible panes receiving a rapid sequence of `WindowEvent::Resized` events followed by idle time.
- **When:** Intermediate resize events arrive faster than the throttle interval and then stop at a final size.
- **Then:** Intermediate targets are coalesced/throttled, and the trailing convergence deadline emits the final target size so all visible panes converge with zero dropped updates (and returning to the last-sent size before the deadline cancels the pending send).

### Server prioritizes focused/visible panes and bounds per-turn commits
- **Given:** Multiple tabs and panes on `harbor-server` (focused pane or expanded scratchpad, secondary visible panes in the active tab, and background tab panes) all receiving new resize targets simultaneously with ready barriers.
- **When:** `ServerWorkspace::resize_panes` ingests the batch and successive server loop turns execute `poll_pending_resizes`.
- **Then:** `resize_panes` does not synchronously commit all panes in one turn; each loop turn commits at most `1` ready session in order: focused pane (including expanded scratchpad when active) first, then remaining active-tab visible panes, then background tabs fairly via round-robin; all sessions converge promptly via short wake timeouts.

### Ordered PTY byte/barrier guarantees and intent separation hold under concurrent output
- **Given:** A multi-pane server session actively receiving PTY output while rapid overlapping resize targets arrive (including shrinking, growing, and returning to an earlier size).
- **When:** Barrier ACKs arrive interleaved with pre-ACK and post-ACK output chunks and `poll_pending_resizes` runs.
- **Then:** Pre-ACK bytes parse under the old geometry, post-ACK bytes after commit parse under the new committed geometry, superseded targets never overwrite newer intent, configuration-owned barriers remain undisturbed ([ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md)), and every session converges to its latest requested dimensions.

## Decisions

- **Choice:** Use periodic throttling during active dragging (`~50–65 ms`, latest-target wins) with immediate flush on release/cancel, and immediate dispatch for non-drag discrete resizes.
  - **Reason/source:** Confirmed during `/grimoire-refine` on 2026-12-25. Gives live visual feedback during drags while preventing resize storms and eliminating the existing unconditional `65 ms` lag on discrete layout changes (`src/remote_session/pane_registry.rs`).
- **Choice:** Expose explicit drag lifecycle signals on `SplitPane` for divider drags, and rely on client throttling plus a trailing convergence timer for OS window resizes (no Win32 `WM_ENTERSIZEMOVE`/`WM_EXITSIZEMOVE` subclass hook).
  - **Reason/source:** Confirmed during `/grimoire-refine` on 2026-12-25. Keeps `winit` host abstraction clean and testable without platform-specific window-message hooks, while giving exact release flushing for in-app split-divider drags.
- **Choice:** Enable `Terminal::use_host_resize_scheduling()` on all server sessions and bound `poll_pending_resizes` to at most `1` ready commit per server loop turn in priority order (focused pane / active scratchpad → active-tab visible panes → background tabs round-robin) with a short wake timeout when additional `ReadyToCommit` sessions remain.
  - **Reason/source:** Confirmed during `/grimoire-refine` on 2026-12-25. Directly applies [ADR 0095](../adr/0095-event-driven-resize-barrier-and-shared-reader-dispatch.md) and [ADR 0096](../adr/0096-bounded-multi-tab-resize-scheduling.md) to `harbor-server`, reusing existing `harbor-terminal` scheduling APIs (`crates/harbor-terminal/src/resize.rs`).
- **Choice:** Keep the existing `ClientMessage::ResizePanes` and `PaneActionDto::SetSplitRatio` IPC contracts with no new fields and no `PROTOCOL_VERSION` bump.
  - **Reason/source:** Confirmed during `/grimoire-refine` on 2026-12-25. Existing wire messages already carry latest target dimensions and authoritative split ratios ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)).

## Test Plan

- **Unit and widget tests:**
  - `crates/harbor-widget/tests/split_pane.rs`: verify drag start/end/cancel lifecycle callbacks fire accurately alongside `on_ratio_commit` (including cancel without commit and zero-delta release).
  - `src/remote_session/pane_registry.rs` unit tests: verify `plan_pane_resize` covers initial immediate send, discrete non-drag immediate send, active-drag throttling, release flush, trailing convergence, and returning-to-last-sent cancellation.
  - `crates/harbor-server/src/workspace/tests.rs`: verify `resize_panes` only queues intent, `poll_pending_resizes` bounds commits to `≤ 1` ready session per turn, priority order (focused / active scratchpad → active tab → background round-robin), fair rotation across background tabs, intent-vs-committed separation, and `earliest_deadline` prompt wakeup when more `ReadyToCommit` sessions exist.
- **Integration / E2E tests:**
  - `crates/harbor-server/tests/server_runtime.rs` and/or `tests/client_server_e2e.rs`: multi-pane resize coalescing, focused-pane priority, final-size convergence with no dropped updates, and concurrent PTY output barrier ordering ([ADR 0095](../adr/0095-event-driven-resize-barrier-and-shared-reader-dispatch.md)).
- **Local quality gates:**
  - `cargo test --workspace`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - `cargo clippy --all-targets --all-features -- -D warnings`

## Out of Scope

- Single-pane `harbor-terminal` primary-buffer reflow optimization (tracked separately in `#377` / [Spec 0083](./0083-primary-buffer-resize-reflow-optimization.md)).
- Win32 `WM_ENTERSIZEMOVE` / `WM_EXITSIZEMOVE` subclass hooks for OS window-border drag-release detection.
- Moving individual reflow or native PTY resize operations onto worker threads (explicitly rejected by [ADR 0096](../adr/0096-bounded-multi-tab-resize-scheduling.md)).
- Adding IPC protocol fields or bumping `PROTOCOL_VERSION`.
