# Multi-Pane Drag-Resize Throttling and Scheduling

**Source:** [0084-multi-pane-drag-resize-scheduling.md](../../spec/0084-multi-pane-drag-resize-scheduling.md) (GitHub Issue `#381`, parent tracker `#275` Phase 3 / `M7`, complements `#377`)
**Ticket folder:** `.grimoire/ticket/0084-multi-pane-drag-resize-scheduling/`

## Overview

Deliver client-side drag-resize coalescing/throttling with immediate release flush and discrete dispatch, plus server-side host-driven bounded and prioritized multi-pane resize scheduling, while preserving [ADR 0095](../../adr/0095-event-driven-resize-barrier-and-shared-reader-dispatch.md) barrier ordering, [ADR 0096](../../adr/0096-bounded-multi-tab-resize-scheduling.md) intent-vs-committed separation, [ADR 0059](../../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md) atomic config reload boundaries, [ADR 0140](../../adr/0140-harbor-widget-layered-external-api-design.md) widget API compatibility, and existing `harbor-ipc` wire contracts.

## Delivery Surfaces

- `crates/harbor-server/src/workspace/session.rs` (enable `Terminal::use_host_resize_scheduling()` on server sessions)
- `crates/harbor-server/src/workspace/commands.rs` and `crates/harbor-server/src/workspace.rs` (intent-only `resize_panes`, bounded priority-ordered `poll_pending_resizes`, background round-robin state, `earliest_deadline`)
- `crates/harbor-server/src/runtime.rs` (server-loop wake timeout when additional `ReadyToCommit` sessions remain)
- `crates/harbor-widget/src/widgets/split_pane.rs` (explicit drag start/end/cancel callbacks alongside `on_ratio_commit`)
- `crates/harbor-app/src/workspace.rs` and `crates/harbor-app-ui/src/workspace.rs` (active divider-drag state and release-flush trigger propagation)
- `src/remote_session/pane_registry.rs` (drag-aware throttling, release flush, discrete immediate dispatch, and trailing convergence in `plan_pane_resize` / `sync_pane_allocations`)
- Tests: `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-widget/tests/split_pane.rs`, `src/remote_session/pane_registry.rs`, `crates/harbor-server/tests/server_runtime.rs`, and/or `tests/client_server_e2e.rs`

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0003 | End-to-end verification of server focused-pane priority, bounded per-turn commits, and barrier ordering requires the server host-driven scheduler from T0001. |
| T0002 | T0003 | End-to-end verification of client drag-resize coalescing, throttling, release flush, and discrete immediate dispatch requires the client drag lifecycle and planner from T0002. |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001, T0002 | Disjoint crate ownership (`harbor-server` vs. `harbor-widget`/`harbor-app`/`harbor-app-ui`/`src/remote_session`) with no IPC protocol changes | Can execute in parallel; both must preserve existing `ClientMessage::ResizePanes` and `PaneActionDto::SetSplitRatio` wire contracts. |
| T0003 | Depends on final behavior of both T0001 and T0002 | Execute only after both T0001 and T0002 land; verify full multi-pane scenarios and all workspace quality gates. |

## Recommended Order

1. **T0001** and **T0002** in parallel (or sequentially in either order, since they touch disjoint crates and keep IPC unchanged).
2. **T0003** after both **T0001** and **T0002** complete, to add end-to-end multi-pane verification and run full quality gates.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-server-bounded-prioritized-resize-scheduling.md](./T0001-server-bounded-prioritized-resize-scheduling.md) | Host-driven, bounded, priority-ordered server multi-pane resize scheduling |
| T0002 | [T0002-client-drag-resize-throttling-and-release-flush.md](./T0002-client-drag-resize-throttling-and-release-flush.md) | Client drag-lifecycle signals, throttled drag updates, release flush, and immediate discrete resizes |
| T0003 | [T0003-multi-pane-drag-resize-e2e-verification.md](./T0003-multi-pane-drag-resize-e2e-verification.md) | End-to-end multi-pane drag-resize tests and full workspace quality-gate verification |
