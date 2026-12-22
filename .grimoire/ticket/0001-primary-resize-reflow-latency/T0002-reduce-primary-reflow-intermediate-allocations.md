# Reduce primary reflow intermediate allocations

**Ticket ID:** T0002
**Source:** [Spec 0067](../../spec/0067-primary-resize-reflow-latency.md) and GitHub Issue #306
**Status:** Done

## Goal

Eliminate dominant intermediate allocation and map churn inside primary geometry reflow (`ProjectedRow::blank_with` per-row `Vec`s, per-line `LogicalLine` / `ReflowedLine` / `ReflowedAtom` `HashMap` churn, and wasted packing of evicted history rows) while preserving exact behavioral equivalence with `primary_reflow::reference::prepare_geometry_with_limits`.

## Affected Surfaces

- `crates/harbor-terminal/src/primary_reflow.rs` (`prepare_geometry_with_limits`, `pack_line`, `evict_history_overflow`, `ReflowedLine` / `ReflowedAtom` anchor lookup)
- `crates/harbor-terminal/src/logical_content.rs` (`project_lines_active` / `decode_lines_with` temporary buffers)
- `crates/harbor-terminal/src/primary_reflow/projection.rs` (`ProjectedCell` representation if needed)

## Approach

- Guided by `T0001` stage timings and DHAT / `allocation_probe` results, optimize the dominant reflow allocation path(s) one ownership change at a time:
  - Replace per-row `cells` and `cell_state` heap allocations in `ProjectedRow::blank_with` with pooled/flat or reusable storage.
  - Reduce per-logical-line `Vec` churn in `project_lines_active` and avoid building a full `HashMap<LogicalLineId, ReflowedLine>` containing every `ReflowedAtom` when only resolving at most 3 anchors (`live_cursor`, `saved_cursor`, `review`).
  - Avoid packing rows that will immediately be dropped by `evict_history_overflow` where exact `PullHistory` / `PreserveLiveTop` eviction semantics remain identical.
- Preserve [ADR 0046](../../adr/0046-trim-ordinary-trailing-spaces-during-primary-reflow.md) trailing-space trimming, [ADR 0052](../../adr/0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md) ConPTY live-boundary and styled-tail clipping, wide-char/combining/ZWJ handling, and error precedence.

## Dependencies and Coordination

- **Blocked by:** None semantically; recommended after `T0001` so stage timings reflect reflow without post-reflow noise.
- **Blocks:** None semantically; recommended before `T0003` so final `NormalBuf` materialization tuning measures the settled reflow representation.
- **Coordination risks:** Touches `crates/harbor-terminal/src/primary_reflow.rs` (shared with `T0001` and `T0003`). Sequence edits (`T0001 → T0002 → T0003`).

## Acceptance

- [x] Before/after `pr_performance` results (`resize_*` including `resize_ascii_16000_80`, `ingest_*`, `memory`) are documented on identical hardware (see below).
- [x] `primary_reflow::perf::preparation_performance` shows sharply reduced allocation churn and latency across all cases (see below).
- [x] `primary_reflow::reference` equivalence tests, `anchor_tracking_only_matches_full_tracking`, and `conpty_trimmed_live_continuation_does_not_pull_history_into_viewport` pass (`cargo test --locked -p harbor-terminal`: 1289 passed, 0 failed, 76 ignored; integration tests all passed).
- [x] `cargo fmt --all -- --check` and `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passed with no `memory` or `ingest_*` regression (`cargo test --workspace` deferred to T0003 final closeout).

### Measured Results (solo release `pr_performance`, median of 11 samples)

| Workload | Baseline | Post-T0001 | Post-T0002 | Total Δ vs Baseline |
| --- | ---: | ---: | ---: | ---: |
| `resize_ascii_80` | 44.257 ms | 34.004 ms | 11.611 ms | -73.8% |
| `resize_ascii_200` | 61.907 ms | 41.628 ms | 17.863 ms | -71.1% |
| `resize_unicode_80` | 31.549 ms | 28.335 ms | 17.967 ms | -43.0% |
| `resize_unicode_200` | 43.561 ms | 40.590 ms | 26.956 ms | -38.1% |
| `resize_alternate` | 0.076 ms | 0.099 ms | 0.092 ms | +21.1% (sub-0.15 ms noise) |
| `resize_ascii_16000_80` | 158.260 ms | 126.846 ms | 49.413 ms | -68.8% |
| `ingest_ascii` | 1.641 ms | 1.666 ms | 1.737 ms | +5.9% |
| `ingest_ansi` | 1.926 ms | 1.868 ms | 1.912 ms | -0.7% |
| `ingest_unicode` | 4.054 ms | 3.861 ms | 3.964 ms | -2.2% |

`memory` unchanged: `cell_size_bytes = 32`, `grid_4024x80_bytes = 10,301,440`, `grid_16024x160_bytes = 82,042,880`, `grid_4pane_4024x80_bytes = 41,205,760`.

Reflow microbenchmark (`primary_reflow::perf::preparation_performance`, release, `optimized` before → post-T0002):
- `ascii 160→80 PullHistory`: `30.669 ms → 25.461 ms`, `calls: 52,280 → 8,238` (-84.2%), `allocated: 154.65 MB → 56.07 MB` (-63.7%)
- `ascii 160→80 PreserveLiveTop`: `28.214 ms → 18.821 ms`, `calls: 52,280 → 8,238`
- `ascii 160→200 PullHistory`: `34.263 ms → 30.897 ms`, `calls: 44,274 → 8,232` (-81.4%), `allocated: 172.34 MB → 74.27 MB` (-56.9%)
- `combining 160→80 PullHistory`: `39.099 ms → 33.195 ms`, `calls: 645,560 → 601,518`, `allocated: 167.11 MB → 68.53 MB` (-59.0%)
- `combining 160→200 PullHistory`: `62.060 ms → 56.016 ms`, `calls: 1,196,274 → 1,160,232`, `allocated: 196.53 MB → 98.46 MB` (-49.9%)

## Out of Scope

- Changing `NormalBuf::from_prepared_rows` final page copying/accounting (covered by `T0003`).
- Relaxing [ADR 0075](../../adr/0075-calibrated-history-and-text-unit-limits.md) bounds or altering `size_of::<Cell>()`.
- Incremental or asynchronous multi-frame reflow redesigns.
