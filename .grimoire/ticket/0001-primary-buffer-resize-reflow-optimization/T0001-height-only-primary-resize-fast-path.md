# Height-Only Primary Resize Fast Path

**Ticket ID:** T0001
**Source:** [Spec 0083](../../spec/0083-primary-buffer-resize-reflow-optimization.md), [Issue #377](https://github.com/wangjq4214/harbor/issues/377)
**Status:** Todo

## Goal

Add a same-column height-only primary resize fast path (`cols == self.cols()` and `rows != self.rows()`) that avoids full logical decoding and per-glyph repacking while preserving `PullHistory` and `PreserveLiveTop` viewport policies, cursor/review/command-tracker anchors, and ADR 0075 history limits.

## Affected Surfaces

- `crates/harbor-terminal/src/screen/resize.rs` (`prepare_primary_buffer`)
- `crates/harbor-terminal/src/normal_buf/preparation.rs` (detached height-only buffer construction helper, if needed)
- `scripts/ci/performance_probe.rs` (add height-only primary resize workload measurement)
- Primary resize / anchor / ConPTY tests under `crates/harbor-terminal/src/`

## Approach

- Mirror the existing geometry-preserving history-limit retrim branch in `prepare_primary_buffer` (`screen/resize.rs`).
- Handle both `ReflowViewport::PullHistory` (reclaim retained history rows into taller viewport, or push excess live rows into scrollback when shrinking) and `ReflowViewport::PreserveLiveTop` (keep live/history boundary consistent with ConPTY producer geometry).
- Project live cursor, saved cursor, review offset, and command-tracker anchors accurately, keeping transactional `&self` failure semantics intact.
- Add a height-only primary resize case to `scripts/ci/performance_probe.rs` and compare before/after timings on identical hardware.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** None.
- **Coordination risks:** Shares `crates/harbor-terminal/src/normal_buf/preparation.rs` with T0003 and `scripts/ci/performance_probe.rs` with T0004. Keep height-only helper cleanly isolated from `from_prepared_flat`.

## Acceptance

- [ ] Same-column height-only primary resizes (taller and shorter) bypass `PreparedPrimaryResize::prepare_geometry_with_tracking` logical decode/repack.
- [ ] Output matches the full reflow reference path for grid contents, live/saved cursor positions, review offset, command-tracker anchors, `head_truncated`, and ADR 0075 history bounds under both `PullHistory` and `PreserveLiveTop`.
- [ ] Before/after latency for the new height-only resize benchmark is recorded on identical hardware.
- [ ] `cargo test --workspace` (relevant resize/anchor suites) and `./scripts/dev/test_pty.ps1` pass.

## Out of Scope

- Column-width changes (`cols != self.cols()`).
- Changing `Cell.extra` ownership (T0002) or multi-pane scheduling (Issue #381).
