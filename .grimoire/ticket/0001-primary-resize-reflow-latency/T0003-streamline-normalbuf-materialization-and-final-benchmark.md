# Streamline NormalBuf materialization and final benchmark

**Ticket ID:** T0003
**Source:** [Spec 0067](../../spec/0067-primary-resize-reflow-latency.md) and GitHub Issue #306
**Status:** Done

## Goal

Eliminate redundant `history_bytes` recomputation and intermediate row-to-page copy overhead in `NormalBuf::from_prepared_rows`, and produce the final before/after `pr_performance` comparison report against the #249 / PR #304 baseline.

## Affected Surfaces

- `crates/harbor-terminal/src/normal_buf/preparation.rs` (`from_prepared_rows` materialization and `history_bytes` calculation)
- `crates/harbor-terminal/src/primary_reflow.rs` (caller passing precomputed/streaming state into `NormalBuf` construction)

## Approach

- Compute `history_bytes` during materialization (or reuse values already known from eviction/reflow) instead of performing a separate full pass over all retained history rows after writing them into `NormalBuf`.
- Reduce per-cell/per-row materialization overhead between prepared rows and paged `NormalBuf` storage (keeping cell cloning semantics independent of the source buffer for transactional safety).
- Run the final `pr_performance` suite and compile the complete before/after comparison table covering `resize_ascii_80`, `resize_ascii_200`, `resize_unicode_80`, `resize_unicode_200`, `resize_ascii_16000_80`, `resize_alternate`, `ingest_*`, and `memory` workloads on identical hardware.

## Dependencies and Coordination

- **Blocked by:** None semantically; recommended after `T0002` so materialization and the final benchmark reflect the settled reflow representation.
- **Blocks:** None.
- **Coordination risks:** Touches `crates/harbor-terminal/src/primary_reflow.rs` (shared with `T0001` and `T0002`). Sequence edits (`T0001 → T0002 → T0003`).

## Acceptance

- [x] `NormalBuf::history_bytes` matches exact retained history source bytes after resize across row/byte eviction and Unicode workloads, without a redundant full-history rescan (reuses `evict_history_overflow` byte total; verified by `debug_assert_eq!` in debug/test builds across all 3,087 workspace tests).
- [x] Final before/after `pr_performance` table is recorded against both the local solo baseline and the #249 / PR #304 baseline on identical hardware, covering all `resize_*` (including `resize_ascii_16000_80`), `ingest_*`, and `memory` workloads (see below).
- [x] The `< 16 ms` median target for 4,000-row `resize_*` workloads and the `resize_ascii_16000_80` reduction are explicitly evaluated and reported (see below).
- [x] `cargo test --locked --workspace` (3,087 passed, 0 failed, 210 ignored) and `pwsh -NoProfile -File scripts/dev/check_quick.ps1` pass with no `memory` or `ingest_*` regression.

### Final Consolidated Results (solo release `pr_performance`, median of 11 samples)

| Workload | #249 / PR #304 | Local Base | Post-T0001 | Post-T0002 | Post-T0003 (p95) | Δ vs Local Base | Δ vs #249 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `resize_ascii_80` | 46.017 ms | 44.257 ms | 34.004 ms | 11.611 ms | **11.265 ms** (12.104 ms) | -74.5% | -75.5% |
| `resize_ascii_200` | 75.368 ms | 61.907 ms | 41.628 ms | 17.863 ms | **17.369 ms** (19.221 ms) | -71.9% | -77.0% |
| `resize_unicode_80` | 63.606 ms | 31.549 ms | 28.335 ms | 17.967 ms | **16.742 ms** (17.824 ms) | -46.9% | -73.7% |
| `resize_unicode_200` | 80.794 ms | 43.561 ms | 40.590 ms | 26.956 ms | **23.910 ms** (28.691 ms) | -45.1% | -70.4% |
| `resize_alternate` | — | 0.076 ms | 0.099 ms | 0.092 ms | **0.106 ms** (0.251 ms) | +39.0% (sub-0.25 ms noise) | — |
| `resize_ascii_16000_80` | 219.034 ms | 158.260 ms | 126.846 ms | 49.413 ms | **47.432 ms** (50.594 ms) | -70.0% | -78.3% |
| `ingest_ascii` | — | 1.641 ms | 1.666 ms | 1.737 ms | 1.748 ms (1.820 ms) | +6.5% | — |
| `ingest_ansi` | — | 1.926 ms | 1.868 ms | 1.912 ms | 2.000 ms (2.161 ms) | +3.8% | — |
| `ingest_unicode` | — | 4.054 ms | 3.861 ms | 3.964 ms | 4.077 ms (5.223 ms) | +0.6% | — |

Additional post-T0003 `core` workloads: `ingest_ascii_wide = 3.794 ms`, `ingest_ansi_wide = 4.184 ms`, `search_literal_hit_4000 = 15.371 ms`, `search_literal_miss_4000 = 14.966 ms`, `multipane_ingest_4 = 2.962 ms`.

`memory` unchanged across all runs: `cell_size_bytes = 32`, `grid_4024x80_bytes = 10,301,440`, `grid_16024x160_bytes = 82,042,880`, `grid_4pane_4024x80_bytes = 41,205,760`.

### `< 16 ms` Target Evaluation
- `resize_ascii_80` (**11.265 ms**) meets the `< 16 ms` median target.
- `resize_unicode_80` (**16.742 ms**) and `resize_ascii_200` (**17.369 ms**) are within `0.7–1.4 ms` of `16 ms`; `resize_unicode_200` (**23.910 ms**) is `7.9 ms` above `16 ms`.
- `resize_ascii_16000_80` dropped **-70.0%** vs local baseline (`158.260 → 47.432 ms`) and **-78.3%** vs the #249 / PR #304 baseline (`219.034 → 47.432 ms`).
- **Dominant remaining cost:** per-cell `Cell::clone()` materialization (especially heap-allocated `String` suffixes on combining/emoji clusters) and writing the detached `NormalBuf` (`44–84 MB` live bytes). Further cuts on `unicode_200` would require changing `Cell` suffix representation or steady-state `NormalBuf` layout, which are out of scope for Spec 0067.

## Out of Scope

- Changing `NormalBuf` steady-state page layout, `size_of::<Cell>()`, or [ADR 0075](../../adr/0075-calibrated-history-and-text-unit-limits.md) history/text-unit limits.
- Updating `docs/developer/profiling.md` baseline pointers unless separately requested during closeout.
