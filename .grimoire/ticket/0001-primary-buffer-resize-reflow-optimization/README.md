# Primary-Buffer Resize and Reflow Optimization

**Source:** [Spec 0083](../../spec/0083-primary-buffer-resize-reflow-optimization.md), [Issue #377](https://github.com/wangjq4214/harbor/issues/377)
**Ticket folder:** `.grimoire/ticket/0001-primary-buffer-resize-reflow-optimization/`

## Overview

Reduce primary-buffer resize and reflow latency and temporary allocations inside `harbor-terminal` one ownership path at a time, building on `#306` / PR `#347`. Preserves `size_of::<Cell>() == 32 B`, transactional `&self` detached preparation, ConPTY `PreserveLiveTop` behavior (ADR 0052), trailing-space trimming (ADR 0046), `ContentAnchor` stability (ADR 0042), and ADR 0075 history bounds.

Multi-pane drag-resize throttling and scheduling are tracked separately in [Issue #381](https://github.com/wangjq4214/harbor/issues/381).

## Delivery Surfaces

- `crates/harbor-terminal/src/screen/resize.rs` (height-only dispatch)
- `crates/harbor-terminal/src/model.rs` (`Cell.extra` ownership via `Arc<CellExtra>`)
- `crates/harbor-terminal/src/logical_content.rs` (unwrapped/simple ASCII bypass)
- `crates/harbor-terminal/src/primary_reflow.rs` (compact projection, bounded pre-eviction packing, inline byte accounting)
- `crates/harbor-terminal/src/normal_buf/preparation.rs` (avoiding redundant default-fill and double initialization)
- `crates/harbor-terminal/src/primary_reflow/perf.rs` and `scripts/ci/performance_probe.rs` (before/after latency, memory, and allocation evidence)

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0003 | T0004 | Bounded pre-eviction packing and inline byte accounting build directly on T0003's unwrapped/ASCII fast path and compact `FlatProjectedRows` / `NormalBuf::from_prepared_flat` layout |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001, T0003 | Shared file (`crates/harbor-terminal/src/normal_buf/preparation.rs`) | Keep height-only helper cleanly separated from `from_prepared_flat` changes, or sequence edits if working in one branch |
| T0001, T0004 | Shared benchmark files (`scripts/ci/performance_probe.rs`, `crates/harbor-terminal/src/primary_reflow/perf.rs`) | T0001 adds the height-only benchmark case; T0004 records the consolidated final before/after report |

## Recommended Order

1. **T0001** — Height-only primary resize fast path (`cols` unchanged).
2. **T0002** — Shared `CellExtra` COW ownership (`Option<Arc<CellExtra>>`). *(Independent; can run in parallel with T0001.)*
3. **T0003** — Direct unwrapped/simple ASCII row fast path and compact materialization.
4. **T0004** — Bounded pre-eviction packing, inline byte accounting, and consolidated verification/benchmark report. *(Blocked by T0003.)*

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-height-only-primary-resize-fast-path.md](./T0001-height-only-primary-resize-fast-path.md) | Same-column height-only primary resize bypasses full logical decode and repacking while preserving anchors, viewport policy, and history bounds |
| T0002 | [T0002-shared-cell-extra-cow-ownership.md](./T0002-shared-cell-extra-cow-ownership.md) | `Cell.extra` uses `Option<Arc<CellExtra>>` with COW mutation isolation, keeping `size_of::<Cell>() == 32 B` and cutting Unicode reflow cloning |
| T0003 | [T0003-direct-ascii-row-and-compact-materialization.md](./T0003-direct-ascii-row-and-compact-materialization.md) | Unwrapped/simple ASCII rows bypass `LogicalLineGlyph` decode and eliminate redundant padding/double-initialization copies |
| T0004 | [T0004-bounded-eviction-packing-and-byte-accounting.md](./T0004-bounded-eviction-packing-and-byte-accounting.md) | Narrowing with history overflow skips guaranteed-evicted prefix packing, accumulates `row_source_bytes` inline, and closes #377 verification |
