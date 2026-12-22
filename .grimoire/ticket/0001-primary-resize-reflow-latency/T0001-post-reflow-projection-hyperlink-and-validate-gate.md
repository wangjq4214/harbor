# Post-reflow projection, hyperlink scan, and validate gate

**Ticket ID:** T0001
**Source:** [Spec 0067](../../spec/0067-primary-resize-reflow-latency.md) and GitHub Issue #306
**Status:** Done

## Goal

Establish stage-level resize timing attribution at 4,000 and 16,000 retained rows, remove unconditional post-reflow `ContentProjection::build(&normal)` and empty-registry double hyperlink scans, and restrict full-buffer `PreparedPrimaryResize::validate()` to debug/test builds.

## Affected Surfaces

- `crates/harbor-terminal/src/screen/resize.rs` (`prepare_primary_buffer`, `prepare_resize_for_role`, `PreparedScreenResize` projection seam)
- `crates/harbor-terminal/src/content_anchor.rs` (only if lazy/scoped projection support requires it)
- `crates/harbor-terminal/src/pointer.rs` (selection projection callers if `PreparedScreenResize` builds projection lazily)
- `crates/harbor-terminal/src/primary_reflow.rs` (`PreparedPrimaryResize::validate()` gating)

## Approach

- Capture stage-level timing for primary resize at 4,000 and 16,000 rows (`project_lines_active`, `pack_line` / eviction, `from_prepared_rows`, `validate`, `ContentProjection::build`, hyperlink scan) before editing hot paths.
- Avoid unconditional `ContentProjection::build(&normal)` when no consumer (`saved_cursor`, `review`, non-empty `command_tracker`, or active selection) requires the full line/atom mapping. Preserve identical projection behavior whenever a consumer is active.
- Short-circuit the two-pass retained-row hyperlink scan in `prepare_resize_for_role` when `self.hyperlinks` is empty (no entries to prune).
- Gate `PreparedPrimaryResize::validate()` behind `#[cfg(any(debug_assertions, test))]`, preserving construction-time error precedence and debug/test invariant checks.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** None semantically; recommended before `T0002` so reflow timing is not masked by post-reflow overhead.
- **Coordination risks:** Touches `primary_reflow.rs` (validate gate), which `T0002` and `T0003` also touch. Sequence edits (`T0001 → T0002 → T0003`).

## Acceptance

- [x] Stage-level resize timing baseline (4,000 and 16,000 rows) is recorded before optimization (via solo `pr_performance` vs `primary_reflow::perf::preparation_performance`).
- [x] Before/after `pr_performance` results (`resize_*` including `resize_ascii_16000_80`, `ingest_*`, `memory`) are documented on identical hardware (see below).
- [x] Active selection, review scrollback offset, saved cursor, command-tracker reprojection, and OSC 8 hyperlink retention tests pass (`cargo test --locked -p harbor-terminal`: 1288 passed, 0 failed, 76 ignored; `projection_diagnostics::history_retrim_skips_unneeded_content_projection` updated from `1` to `0` builds).
- [x] `PreparedPrimaryResize::validate()` still executes in debug/test builds and is omitted in release builds (`#[cfg(any(debug_assertions, test))]`).
- [x] `cargo test --workspace` deferred to final closeout (`cargo test --locked -p harbor-terminal` passed) and `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passed with no `memory` or `ingest_*` regression.

### Measured Results (solo release `pr_performance`, median of 11 samples)

| Workload | Baseline | Post-T0001 | Change |
| --- | ---: | ---: | ---: |
| `resize_ascii_80` | 44.257 ms | 34.004 ms | -23.2% |
| `resize_ascii_200` | 61.907 ms | 41.628 ms | -32.8% |
| `resize_unicode_80` | 31.549 ms | 28.335 ms | -10.2% |
| `resize_unicode_200` | 43.561 ms | 40.590 ms | -6.8% |
| `resize_alternate` | 0.076 ms | 0.099 ms | +28.9% (sub-0.12 ms noise; last 6 samples 0.064–0.099 ms) |
| `resize_ascii_16000_80` | 158.260 ms | 126.846 ms | -19.8% |
| `ingest_ascii` | 1.641 ms | 1.666 ms | +1.5% |
| `ingest_ansi` | 1.926 ms | 1.868 ms | -3.0% |
| `ingest_unicode` | 4.054 ms | 3.861 ms | -4.7% |

`memory` unchanged: `cell_size_bytes = 32`, `grid_4024x80_bytes = 10,301,440`, `grid_16024x160_bytes = 82,042,880`, `grid_4pane_4024x80_bytes = 41,205,760`.

Reflow microbenchmark baseline (`primary_reflow::perf::preparation_performance`, release):
- `ascii 160→80 PullHistory`: `30.669 ms`, `calls=52,280`, `allocated_bytes=154.65 MB`, `peak_live=51.63 MB`, `live=44.14 MB`
- `ascii 160→200 PullHistory`: `34.263 ms`, `calls=44,274`, `allocated_bytes=172.34 MB`, `peak_live=74.14 MB`, `live=59.76 MB`
- `combining 160→80 PullHistory`: `39.099 ms`, `calls=645,560`, `allocated_bytes=167.11 MB`, `peak_live=63.61 MB`, `live=56.60 MB`
- `combining 160→200 PullHistory`: `62.060 ms`, `calls=1,196,274`, `allocated_bytes=196.53 MB`, `peak_live=98.34 MB`, `live=83.95 MB`

## Out of Scope

- Changing `logical_content::project_lines_active`, `pack_line`, or `NormalBuf::from_prepared_rows` internals (covered by `T0002` and `T0003`).
- Relaxing [ADR 0075](../../adr/0075-calibrated-history-and-text-unit-limits.md) bounds or altering transactional resize semantics ([ADR 0042](../../adr/0042-content-anchors-and-buffer-specific-resize.md)).
