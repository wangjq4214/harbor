# Mutation Revisions and Incremental Terminal Updates

**Status:** Active
**Date:** 2026-10-27
**Applies to:** `crates/harbor-terminal/src/revision.rs`, `crates/harbor-terminal/src/snapshot.rs`, `crates/harbor-terminal/src/update.rs`
**Enforced by:** `crates/harbor-terminal/src/update/tests.rs`, `crates/harbor-terminal/src/update/hot_path_tests.rs`
**Revisit when:** Snapshot acknowledgement returns to full-grid cell equality scans or stops sharing unchanged row payloads.
**Refines:** [ADR 0045](./0045-gpu-independent-terminal-core-boundary.md).

## Context

Cloned `TerminalSnapshot` reads and `Screen::matches_snapshot` full-grid cell equality scans during `acknowledge_update` scaled with visible grid size even when rows were unchanged.

## Decision

- Replace full-grid content equality during `acknowledge_update` with mutation-revision provenance validation plus a private shared snapshot identity: any intervening relevant mutation (including `A -> B -> A` content changes or non-cell state changes) invalidates an earlier unacknowledged update.
- Use row-shared incremental `SnapshotCells` projection so ordinary unchanged or local-change updates copy only modified row payloads rather than unconditionally cloning the full visible grid (reserving full reconstruction for initial projection, resize, and invalidation).
- Preserve [ADR 0045](./0045-gpu-independent-terminal-core-boundary.md)'s non-acknowledging read boundary: reading an update never consumes damage; skipped or failed preparation leaves pending changes intact for replay or reconstruction.

## Consequences

- Idle or localized terminal updates avoid O(rows × cols) cloning and equality scans while remaining sound under `A -> B -> A` mutations.
