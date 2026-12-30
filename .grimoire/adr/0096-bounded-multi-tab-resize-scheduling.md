# Bounded Multi-Tab Resize Scheduling

**Status:** Active
**Date:** 2026-10-27
**Applies to:** `crates/harbor-terminal/src/resize.rs`, `crates/harbor-server/src/workspace/resize.rs`, `src/remote_session/pane_registry.rs`, `src/remote_session/topology_sync.rs`
**Enforced by:** `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-terminal/src/terminal/tests/scheduling.rs`
**Revisit when:** Reflow/PTY resize moves to worker threads or multi-pane resize stops bounding per-turn commits.
**Related:** [ADR 0095](./0095-event-driven-resize-barrier-and-shared-reader-dispatch.md).
**Note (2026-12-30):** Bounded multi-tab resize scheduling (`resize_panes`, `poll_pending_resizes`) moved from `workspace/commands.rs` into `crates/harbor-server/src/workspace/resize.rs`, and client resize planning/allocation sync (`RESIZE_THROTTLE`, `plan_pane_resize`, `sync_pane_allocations`) moved into `src/remote_session/topology_sync.rs` with unchanged priority ordering and per-turn admission bounds.

## Context

Event-driven barrier ACKs eliminate synchronous waiting, but visiting all tabs sequentially in a single UI turn when multiple tabs are ready (`resize_all_if_changed`, output drain, idle, or render paths) can still accumulate unbounded UI-thread reflow/PTY resize work.

## Decision

- Use bounded cross-tab scheduling for ordinary allocation-driven resize: publish the latest target to all live tabs, prioritize the active tab, fairly advance background tabs in bounded per-turn batches, and yield between batches across all resize-progress entry paths.
- Keep request intent distinct from per-tab committed geometry so superseded targets never overwrite newer intent (even when returning to a previous size) and partial progress is not reported as all tabs complete. Inactive tabs continue progressing without requiring activation.
- Preserve [ADR 0095](./0095-event-driven-resize-barrier-and-shared-reader-dispatch.md)'s ordered byte/barrier guarantees and [ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md)'s atomic font/config reload boundaries.

## Alternatives Rejected

- Moving individual reflow/native PTY operations onto worker threads or deferring inactive tab resize until activation.

## Consequences

- Prevents multi-tab resize sweeps from stalling the UI, while single-tab reflow/native PTY latency remains an explicit limitation.
