# Direct ASCII Row Fast Path and Compact Materialization

**Ticket ID:** T0003
**Source:** [Spec 0083](../../spec/0083-primary-buffer-resize-reflow-optimization.md), [Issue #377](https://github.com/wangjq4214/harbor/issues/377)
**Status:** Done

## Goal

Eliminate unnecessary `LogicalLineGlyph` decoding for simple unwrapped single-row ASCII lines, and remove redundant full-width padding initialization and double initialization between `FlatProjectedRows` and `NormalBuf::from_prepared_flat` while preserving transactional `&self` detached preparation.

## Affected Surfaces

- `crates/harbor-terminal/src/logical_content.rs` (unwrapped / simple ASCII line bypass)
- `crates/harbor-terminal/src/primary_reflow.rs` (`FlatProjectedRows`, `prepare_geometry_with_tracking`, `pack_line`)
- `crates/harbor-terminal/src/normal_buf/preparation.rs` (`NormalBuf::from_prepared_flat` / `allocate_detached`)
- `crates/harbor-terminal/src/primary_reflow/fast_path_tests.rs` and `perf.rs`

## Approach

- Detect single-row, unwrapped, simple ASCII lines (no wide chars, continuations, isolated marks, suffixes, protected flags, or hyperlinks) so `primary_reflow` copies/slices their extent without constructing per-cell `LogicalLineGlyph` entries when no cursor/anchor tracking or full reflow is required.
- Avoid filling trailing `meaningful_extent..cols` with `ProjectedCell::Padding` and `CellState::default()` in `FlatProjectedRows::push_blank` only to overwrite `0..extent`, and avoid double-initializing detached `NormalBuf` pages before overwriting `0..extent` in `from_prepared_flat`.
- Keep all invariants verified against `primary_reflow::reference::prepare_geometry_with_limits` and `allocation_probe`.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0004 (bounded pre-eviction packing and inline byte accounting build directly on this layout).
- **Coordination risks:** Shares `crates/harbor-terminal/src/normal_buf/preparation.rs` with T0001; keep edits scoped to `from_prepared_flat` / detached allocation.

## Acceptance

- [x] Simple unwrapped single-row ASCII lines bypass full `LogicalLineGlyph` decoding during primary reflow (while complex/wide/combining/styled-edge/cursor-tracked lines stay exact).
- [x] Redundant full-width padding writes in `FlatProjectedRows` and double initialization in detached `NormalBuf` construction are removed.
- [x] Detached output and `retained_history_bytes` match `primary_reflow::reference::prepare_geometry_with_limits` across ASCII, styled, wide, combining/ZWJ, `PullHistory`, and `PreserveLiveTop` test cases.
- [x] Before/after `pr_performance` (`resize_ascii_80`, `resize_ascii_200`) and `primary_reflow::perf` latency + `allocation_probe` allocation counts/bytes are recorded on identical hardware.
- [x] `cargo test --workspace` and `./scripts/dev/test_pty.ps1` pass.

## Out of Scope

- Skipping guaranteed-evicted prefix rows on narrowing overflow (T0004).
- Changing `Cell.extra` ownership (T0002).
