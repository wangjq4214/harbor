# Large-History Primary Resize/Reflow Latency

**Spec ID:** 0067
**Status:** Draft
**Date:** 2026-12-22
**Sources:** GitHub Issue #306 (`Optimize large-history primary resize/reflow latency (4,000–16,000 rows)`), PR #304 / #249 baseline ([`docs/developer/profiling.md`](../../docs/developer/profiling.md), [`scripts/ci/performance_probe.rs`](../../scripts/ci/performance_probe.rs)), [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0046](../adr/0046-trim-ordinary-trailing-spaces-during-primary-reflow.md), [ADR 0052](../adr/0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md), [ADR 0075](../adr/0075-calibrated-history-and-text-unit-limits.md), and settled conversation decisions (2026-12-22).

## Requirements

- **Latency goal:** Reduce large-history primary-buffer resize/reflow latency at 4,000–16,000 retained rows through non-breaking internal optimizations. Target `< 16 ms` median for 4,000-row `resize_*` workloads and a substantial measured reduction on `resize_ascii_16000_80`, compared against the #249 / PR #304 baseline below:

  | Workload (`scripts/ci/performance_probe.rs`) | Baseline Median | Baseline p95 | Baseline Min | Baseline Max |
  | --- | ---: | ---: | ---: | ---: |
  | `resize_ascii_80` (4,000 history, `160 → 80`) | 46.017 ms | 56.566 ms | 40.298 ms | 56.566 ms |
  | `resize_ascii_200` (4,000 history, `160 → 200`) | 75.368 ms | 79.851 ms | 71.523 ms | 79.851 ms |
  | `resize_unicode_80` (4,000 history, `160 → 80`) | 63.606 ms | 73.532 ms | 57.625 ms | 73.532 ms |
  | `resize_unicode_200` (4,000 history, `160 → 200`) | 80.794 ms | 95.377 ms | 55.259 ms | 95.377 ms |
  | `resize_ascii_16000_80` (16,000 history, `160 → 80`) | 219.034 ms | 260.190 ms | 171.444 ms | 260.190 ms |

  Baseline environment: Windows 11 Pro `10.0.26300` · i5-13600KF (14C/20T) · `rustc 1.100.1` · release `pr_performance` (`SCHEMA = 3`, commit `ad4e949` in Issue #306; `docs/developer/profiling.md` records commit `64c63ad` for the same #249 baseline figures).

- **Measurement discipline:** Profile primary-buffer reflow, backing ring allocation/copying, soft-wrap re-splitting, and content-anchor remapping during `Terminal::resize` at 4,000 and 16,000 retained rows. Optimize one ownership path at a time and re-measure with `pr_performance` (and DHAT per `docs/developer/profiling.md` when allocation-bound) after each change.
- **Transactional and semantic correctness:**
  - Preserve detached resize preparation, rollback on PTY failure, and allocation-free infallible commit swap ([ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md)).
  - Preserve `ReflowViewport::PullHistory` and ConPTY `ReflowViewport::PreserveLiveTop` viewport policies, including ConPTY live-boundary and styled-tail clipping semantics ([ADR 0052](../adr/0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md)).
  - Preserve ordinary trailing-space trimming on primary reflow ([ADR 0046](../adr/0046-trim-ordinary-trailing-spaces-during-primary-reflow.md)), wide-character/combining/ZWJ preservation, and `ContentAnchor` stability for live cursor, saved cursor, review viewport, selections, and command tracker.
  - Preserve hyperlink reachability retention across resize.
- **Release validation gate:** Gate full-buffer `PreparedPrimaryResize::validate()` to debug/test builds (`#[cfg(any(debug_assertions, test))]`), relying on construction-time invariants and automated tests in release builds.
- **Bounds and non-regression:** Preserve [ADR 0075](../adr/0075-calibrated-history-and-text-unit-limits.md) limits (`max_rows = 4000` default / `16000` max, `max_bytes = 4 MiB` default / `16 MiB` max, `1024` B per text unit) and avoid regressions in `memory` (`size_of::<Cell>()` / grid sizing) or `ingest_*` workloads without explicit rationale.

## Solution

Address the primary-buffer resize path one ownership boundary at a time, guided by stage-level timing before changing code (exact per-stage percentages are not yet measured):

1. **Post-reflow projection, hyperlink scan, and debug/test validation gate** (`crates/harbor-terminal/src/screen/resize.rs`, `crates/harbor-terminal/src/content_anchor.rs`, `crates/harbor-terminal/src/primary_reflow.rs`, `crates/harbor-terminal/src/pointer.rs`):
   - `BufferState::prepare_primary_buffer` unconditionally calls `ContentProjection::build(&normal)` even when no consumer (`saved_cursor`, `review`, non-empty `command_tracker`, or active selection) needs the full line/atom mapping. Make full projection construction lazy or conditional on active consumers.
   - `BufferState::prepare_resize_for_role` iterates every cell of every retained row twice to collect reachable hyperlink IDs; short-circuit when `self.hyperlinks` has no entries to prune.
   - Gate `PreparedPrimaryResize::validate()` to `#[cfg(any(debug_assertions, test))]`.
2. **Primary reflow intermediate allocations and anchor map churn** (`crates/harbor-terminal/src/primary_reflow.rs`, `crates/harbor-terminal/src/logical_content.rs`, `crates/harbor-terminal/src/primary_reflow/projection.rs`):
   - `logical_content::project_lines_active` allocates separate `generations` and `glyphs` `Vec`s per logical line; `pack_line` allocates two `Vec`s (`cells`, `cell_state`) per output row via `ProjectedRow::blank_with` and populates a `HashMap<LogicalLineId, ReflowedLine>` holding all `ReflowedAtom` entries solely to resolve at most 3 anchors (`live_cursor`, `saved_cursor`, `review`); `evict_history_overflow` drains overflow only after all rows are packed.
   - Reduce per-row/per-line allocation churn, avoid building the full `ReflowedLine`/`ReflowedAtom` map when resolving at most 3 anchors, and avoid unnecessary packing work for evicted history while preserving equivalence with `primary_reflow::reference::prepare_geometry_with_limits`.
3. **Detached `NormalBuf` materialization and duplicate byte accounting** (`crates/harbor-terminal/src/normal_buf/preparation.rs`, `crates/harbor-terminal/src/primary_reflow.rs`):
   - `NormalBuf::from_prepared_rows` materializes from temporary `DetachedRow` slices into paged `NormalBuf` storage and then scans all history rows again to sum `history_bytes`. Streamline materialization/copying and compute `history_bytes` without a redundant full pass.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Resize transaction | `Terminal::try_resize_transaction` → `Screen::prepare_resize_with_viewport` | Target `TerminalSize` and `ReflowViewport` (`PullHistory` / `PreserveLiveTop`) | Detached `PreparedScreenResize` or `PreparationError`; live screen untouched on error or PTY failure |
| Screen-to-primary preparation | `Screen::prepare_resize_with_history` → `BufferState::prepare_primary_buffer` | Role, target dimensions, viewport policy, `HistoryLimits`, optional `normal_source` | `RoleBuffers` with resized `NormalBuf`, resolved cursor/saved cursor/review anchor, command tracker reprojection, and selection projection support |
| Primary geometry reflow | `BufferState::prepare_primary_buffer` → `PreparedPrimaryResize::prepare_geometry_with_limits` | Source `NormalBuf`, target rows/cols, `cursor_floor`, `ReflowViewport`, `retained_cursors`, `HistoryLimits` | Reflowed and evicted `NormalBuf` in a new generation epoch plus resolved `live_cursor`, `saved_cursor`, and `review` projections |
| Selection projection | `PreparedScreenResize` → `PointerInteraction::prepare_resize` | Active/saved-primary/parked-alt selection anchors | Projected `(GenPos, ContentAnchor)` or explicit invalidation when content was evicted or removed |

## End-to-End Tests

### Large-history primary resize (`4,000` and `16,000` rows)
- **Given:** A headless primary `Terminal` populated with 4,000 or 16,000 history rows at width 160 (ASCII and Unicode with wide/combining/emoji clusters).
- **When:** `Terminal::resize(24, 80)` and `Terminal::resize(24, 200)` execute via `scripts/ci/performance_probe.rs`.
- **Then:** Grid width matches target, wide-char/combining/ZWJ content and soft-wrap metadata remain valid, `history_limits` are enforced, and measured release latency meets the target/reduction criteria with no `memory` or `ingest_*` regression.

### Primary resize with active anchors and hyperlinks
- **Given:** A primary `Terminal` with an active selection, non-zero scrollback review offset, saved cursor, command-tracker entries, and OSC 8 hyperlinks across retained rows.
- **When:** `Terminal::resize` changes width and height.
- **Then:** Surviving selections, review position, live/saved cursors, and command-tracker ranges project to their logical content anchors; evicted anchors invalidate cleanly (review clamps to oldest retained position); reachable hyperlinks remain valid and unreachable entries are pruned.

### ConPTY `PreserveLiveTop` boundary and PTY rollback
- **Given:** A session using `ReflowViewport::PreserveLiveTop`, or a session whose PTY resize call fails after preparation.
- **When:** `try_resize_transaction` runs.
- **Then:** `PreserveLiveTop` keeps the live/history boundary and styled-tail clipping rules intact (ADR 0052); on PTY failure, prepared state is discarded and live screen/pointer state remains unchanged (ADR 0042).

## Decisions

- **Choice:** Focus on non-breaking internal optimizations targeting `< 16 ms` median for 4,000-row `resize_*` workloads and a substantial measured reduction on `resize_ascii_16000_80`.
- **Reason/source:** Settled user decision (2026-12-22) balancing responsive drag-resize against avoiding disruptive architecture changes; Issue #306.
- **Choice:** Run `PreparedPrimaryResize::validate()` only under `#[cfg(any(debug_assertions, test))]`.
- **Reason/source:** Settled user decision (2026-12-22); release builds rely on construction-time invariants and automated tests rather than scanning every cell on every resize.
- **Choice:** Keep history/text-unit limits and transactional/reflow semantics unchanged.
- **Reason/source:** Issue #306 explicit non-goals; [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0046](../adr/0046-trim-ordinary-trailing-spaces-during-primary-reflow.md), [ADR 0052](../adr/0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md), [ADR 0075](../adr/0075-calibrated-history-and-text-unit-limits.md).

## Test Plan

- Run `pr_performance` (`scripts/ci/performance_probe.rs`) before and after each ownership-path change on identical hardware and build profile, recording `resize_*` (including `resize_ascii_16000_80`), `ingest_*`, and `memory` (`size_of::<Cell>()` / grid sizing).
- Run `primary_reflow::perf::preparation_performance` (ignored release test) and/or DHAT capture (`docs/developer/profiling.md`) when evaluating allocation-bound changes in `primary_reflow.rs`.
- Run `cargo test --workspace` to verify resize/reflow, `primary_reflow::reference` equivalence, anchor, selection, hyperlink, ConPTY `PreserveLiveTop`, and Unicode correctness tests.
- Run `pwsh -NoProfile -File scripts/dev/check_quick.ps1` before closing each change.

## Out of Scope

- Relaxing or modifying ADR 0075 limits (`max_rows`, `max_bytes`, per-text-unit `1024` B cap).
- Changing `size_of::<Cell>()` or steady-state `NormalBuf` grid memory layout.
- Breaking transactional resize/reflow correctness, wide-char/combining/ZWJ preservation, or `ContentAnchor` stability.
- Incremental or asynchronous multi-frame reflow redesigns.
