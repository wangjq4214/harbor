# Bounded Pre-Eviction Packing and Inline Byte Accounting

**Ticket ID:** T0004
**Source:** [Spec 0083](../../spec/0083-primary-buffer-resize-reflow-optimization.md), [Issue #377](https://github.com/wangjq4214/harbor/issues/377)
**Status:** Todo

## Goal

Avoid allocating and packing history rows that are guaranteed to be evicted under ADR 0075 row or byte budgets during narrowing reflows (such as `160 → 80` on 16,000 retained rows), compute `row_source_bytes` inline during packing rather than rescanning cells in `evict_history_overflow`, and complete final consolidated verification for Issue #377.

## Affected Surfaces

- `crates/harbor-terminal/src/primary_reflow.rs` (`prepare_geometry_with_tracking`, `pack_line`, `evict_history_overflow`)
- `crates/harbor-terminal/src/primary_reflow/perf.rs` and `scripts/ci/performance_probe.rs` (final consolidated before/after results)
- Equivalence and ADR 0075 eviction tests under `crates/harbor-terminal/src/primary_reflow/`

## Approach

- Track per-row `row_source_bytes` inline while packing into the flat buffer so `evict_history_overflow` subtracts precomputed row totals instead of rescanning every cell.
- When narrowing causes retained rows to exceed ADR 0075 `max_rows` / `max_bytes`, avoid retaining/packing prefix rows guaranteed to be evicted (while preserving `head_truncated` metadata on any surviving split logical line, `PreserveLiveTop` live-viewport boundaries, and tracked `ContentAnchor` lines).
- Capture the final consolidated before/after report across `pr_performance` (`resize_*` including `resize_ascii_16000_80`, height-only resize, `memory`, `ingest_*`) and `primary_reflow::perf` (`allocation_probe`).

## Dependencies and Coordination

- **Blocked by:** T0003 (builds directly on T0003's unwrapped/ASCII fast path and compact `FlatProjectedRows` / `NormalBuf::from_prepared_flat` layout).
- **Blocks:** None.
- **Coordination risks:** Shares benchmark files (`scripts/ci/performance_probe.rs`, `crates/harbor-terminal/src/primary_reflow/perf.rs`) with T0001; incorporate T0001's height-only case in the final report.

## Acceptance

- [ ] `evict_history_overflow` reuses inline-computed per-row byte counts rather than rescanning row cells.
- [ ] Narrowing workloads exceeding ADR 0075 history budgets avoid packing guaranteed-evicted prefix rows while producing identical retained rows, `dropped_rows`, `history_content_bytes`, and `head_truncated` flags as `primary_reflow::reference::prepare_geometry_with_limits`.
- [ ] Consolidated before/after `pr_performance` (`resize_*` including `resize_ascii_16000_80`, height-only resize, `memory`, `ingest_*`) and `primary_reflow::perf` latency/allocation results on identical hardware are documented.
- [ ] Full #377 verification gates pass: `cargo test --workspace`, `./scripts/dev/test_pty.ps1`, `pwsh -NoProfile -File scripts/dev/check_quick.ps1`, and `cargo clippy --all-targets --all-features -- -D warnings`.

## Out of Scope

- Relaxing or changing ADR 0075 history row/byte limits.
- Multi-pane drag-resize throttling or scheduling (Issue #381).
