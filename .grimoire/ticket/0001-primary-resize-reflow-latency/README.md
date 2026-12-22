# Large-History Primary Resize/Reflow Latency

**Source:** [Spec 0067](../../spec/0067-primary-resize-reflow-latency.md) and GitHub Issue #306 (`Optimize large-history primary resize/reflow latency (4,000–16,000 rows)`).
**Ticket folder:** `.grimoire/ticket/0001-primary-resize-reflow-latency/`

## Overview

Decompose the non-breaking internal optimizations for primary-buffer resize/reflow latency (4,000–16,000 retained rows) into three independently verifiable ownership-path tickets, targeting `< 16 ms` median for 4,000-row `resize_*` workloads and a substantial measured reduction on `resize_ascii_16000_80` against the #249 / PR #304 baseline.

All tickets preserve [ADR 0042](../../adr/0042-content-anchors-and-buffer-specific-resize.md) transactional semantics, [ADR 0046](../../adr/0046-trim-ordinary-trailing-spaces-during-primary-reflow.md) trailing-space trimming, [ADR 0052](../../adr/0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md) ConPTY live-primary geometry/clipping, [ADR 0075](../../adr/0075-calibrated-history-and-text-unit-limits.md) history/text-unit bounds, and `memory` / `ingest_*` non-regression.

## Delivery Surfaces

- `crates/harbor-terminal/src/screen/resize.rs`
- `crates/harbor-terminal/src/content_anchor.rs`
- `crates/harbor-terminal/src/pointer.rs`
- `crates/harbor-terminal/src/primary_reflow.rs`
- `crates/harbor-terminal/src/primary_reflow/projection.rs`
- `crates/harbor-terminal/src/logical_content.rs`
- `crates/harbor-terminal/src/normal_buf/preparation.rs`
- Benchmarks/evidence via `scripts/ci/performance_probe.rs` (`pr_performance`) and `docs/developer/profiling.md`

## Dependencies

There are no hard semantic cycles between the three ownership paths; each ticket is independently verifiable against the test suite and `pr_performance`. Sequencing below reflects measurement hygiene and shared-file merge minimization rather than hard compile-time blockers.

| Producer | Consumer | Reason |
| --- | --- | --- |
| T0001 | T0002 | Stage-level timing baseline and removal of post-reflow noise establish accurate reflow attribution before modifying `primary_reflow.rs` |
| T0002 | T0003 | Final `NormalBuf` materialization tuning and end-to-end before/after `pr_performance` comparison should measure the settled reflow path |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001, T0002, T0003 | Shared file: `crates/harbor-terminal/src/primary_reflow.rs` | Execute sequentially (`T0001 → T0002 → T0003`) to avoid merge conflicts and keep single-path A/B attribution clean |

## Recommended Order

1. `T0001` — capture stage-level baseline, eliminate unnecessary post-reflow `ContentProjection::build` and empty-registry hyperlink scanning, and gate `validate()` to debug/test builds.
2. `T0002` — reduce intermediate allocations and `ReflowedLine`/`ReflowedAtom` `HashMap` churn in `primary_reflow.rs` / `logical_content.rs` (and wasted packing of evicted rows).
3. `T0003` — streamline `NormalBuf::from_prepared_rows` materialization / duplicate `history_bytes` counting and record the final before/after `pr_performance` table against the #249 / PR #304 baseline.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-post-reflow-projection-hyperlink-and-validate-gate.md](./T0001-post-reflow-projection-hyperlink-and-validate-gate.md) | Stage timing baseline, conditional post-reflow projection, empty-hyperlink fast path, and debug/test-only `validate()` |
| T0002 | [T0002-reduce-primary-reflow-intermediate-allocations.md](./T0002-reduce-primary-reflow-intermediate-allocations.md) | Reduced per-row/per-line allocations, anchor-map churn, and evicted-row packing in primary reflow |
| T0003 | [T0003-streamline-normalbuf-materialization-and-final-benchmark.md](./T0003-streamline-normalbuf-materialization-and-final-benchmark.md) | Single-pass `history_bytes` / streamlined `NormalBuf::from_prepared_rows` and final `pr_performance` comparison report |
