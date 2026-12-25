# Primary-Buffer Resize and Reflow Optimization

**Spec ID:** 0083
**Status:** Draft
**Date:** 2026-12-24
**Sources:** [Issue #377](https://github.com/wangjq4214/harbor/issues/377), [Issue #275](https://github.com/wangjq4214/harbor/issues/275), [PR #347](https://github.com/wangjq4214/harbor/pull/347), [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0046](../adr/0046-trim-ordinary-trailing-spaces-during-primary-reflow.md), [ADR 0052](../adr/0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md), [ADR 0075](../adr/0075-calibrated-history-and-text-unit-limits.md)

## Requirements

1. **Same-column height-only primary resize fast path:**
   - When `cols == self.cols()` and `rows != self.rows()` on the primary buffer (`crates/harbor-terminal/src/screen/resize.rs`, `prepare_primary_buffer`), bypass full logical decoding and per-glyph repacking in `PreparedPrimaryResize::prepare_geometry_with_tracking`.
   - Preserve `ReflowViewport::PullHistory` vs. `ReflowViewport::PreserveLiveTop` viewport semantics, live cursor, saved cursor, review offset, command-tracker `ContentAnchor` projection, and ADR 0075 history row/byte limits.

2. **Shared copy-on-write `CellExtra` ownership:**
   - Change `Cell.extra` in `crates/harbor-terminal/src/model.rs` from `Option<Box<CellExtra>>` to `Option<Arc<CellExtra>>`, using `Arc::make_mut` on mutation paths so cloning cells during detached primary resize/reflow avoids per-cell heap allocation and `String` suffix cloning for combining marks, emoji, underline colors, text overflow metadata, and hyperlinks.
   - Preserve `size_of::<Cell>() == 32 B`, existing `Cell` equality and accessor contracts (`suffix`, `underline_color`, `hyperlink`, `text_overflow`), and mutation isolation (mutating a cloned or reflowed cell must not mutate any other cell sharing the same `Arc<CellExtra>`).
   - Avoid regressions in `ingest_*` workloads without explicit rationale.

3. **Unwrapped / simple ASCII fast path and compact materialization:**
   - Bypass full `LogicalLineGlyph` decoding (`logical_content::visit_lines_active`) for simple unwrapped single-row ASCII lines where no glyph-by-glyph reflow is needed.
   - Eliminate redundant full-width padding initialization in `FlatProjectedRows::push_blank` (`crates/harbor-terminal/src/primary_reflow.rs`) and double initialization in `NormalBuf::allocate_detached` / `NormalBuf::from_prepared_flat` (`crates/harbor-terminal/src/normal_buf/preparation.rs`), while preserving transactional `&self` detached preparation.

4. **Bounded pre-eviction packing and inline history byte accounting:**
   - On narrowing workloads that exceed ADR 0075 row or byte budgets (such as `160 → 80` on 16,000 retained rows), avoid allocating and packing history rows that are guaranteed to be evicted immediately afterward.
   - Compute and carry row source byte counts during packing instead of rescanning cells in `evict_history_overflow`.

5. **Correctness and equivalence invariants:**
   - Preserve transactional `&self` resize/reflow semantics (failure leaves the active screen unchanged).
   - Preserve ConPTY `ReflowViewport::PreserveLiveTop` live/history boundary and styled-tail clipping ([ADR 0052](../adr/0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md)), ordinary trailing-space trimming ([ADR 0046](../adr/0046-trim-ordinary-trailing-spaces-during-primary-reflow.md)), wide-char/combining/ZWJ handling, `ContentAnchor` stability ([ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md)), and ADR 0075 history bounds ([ADR 0075](../adr/0075-calibrated-history-and-text-unit-limits.md)).
   - Produce output strictly equivalent to `primary_reflow::reference::prepare_geometry_with_limits` across ASCII, styled, wide, combining/ZWJ, and mixed workloads.

6. **Profile-driven verification:**
   - Record before/after `pr_performance` (`resize_*`, including `resize_ascii_16000_80`, plus height-only resize coverage, `memory`, and `ingest_*`) and `primary_reflow::perf` latency / `allocation_probe` measurements on identical hardware.
   - Evaluate and verify each optimization ownership path independently rather than gating on a synthetic hard latency threshold.

## Solution

Apply four scoped, independently verifiable optimizations strictly inside `harbor-terminal` while keeping `size_of::<Cell>() == 32 B`, the steady-state paged ring layout (`NormalBuf`), and transactional `&self` detached preparation intact:

1. Add a height-only primary resize path when `cols` is unchanged, mirroring the existing history-limit retrim fast path in `screen/resize.rs` while respecting `ReflowViewport`, cursors, anchors, and ADR 0075 limits.
2. Switch `Cell.extra` from `Option<Box<CellExtra>>` to `Option<Arc<CellExtra>>` with copy-on-write mutation (`Arc::make_mut`), removing per-cell `String` suffix heap clones on `resize_unicode_*`.
3. Add a fast path for simple unwrapped single-row ASCII lines that skips full `LogicalLineGlyph` decoding, and remove redundant full-width padding writes and double initialization across `FlatProjectedRows` and `NormalBuf::from_prepared_flat`.
4. Bound pre-eviction packing so rows guaranteed to overflow ADR 0075 history budgets are not packed and then discarded, and accumulate `row_source_bytes` inline during packing.

Multi-pane drag-resize coalescing, throttling, and scheduling are explicitly separated into [Issue #381](https://github.com/wangjq4214/harbor/issues/381) under Roadmap #275 Phase 3.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Primary resize dispatch | `screen/resize.rs` (`prepare_primary_buffer`) → `primary_reflow.rs` (`PreparedPrimaryResize`) / `normal_buf/preparation.rs` | Target `(rows, cols)`, `ReflowViewport`, `HistoryLimits`, active cursors & anchors | Detached `NormalBuf` + projected live/saved cursors and review/command-tracker anchors; height-only path when `cols` is unchanged |
| Logical decode boundary | `logical_content.rs` (`visit_lines_active`) → `primary_reflow.rs` | `NormalBuf` and `active_count` | Borrowed logical lines or direct unwrapped/simple-ASCII row view without full `LogicalLineGlyph` decoding |
| Materialization boundary | `primary_reflow.rs` (`FlatProjectedRows`) → `normal_buf/preparation.rs` (`NormalBuf::from_prepared_flat`) | Contiguous cells, states, row metadata, and precomputed `retained_history_bytes` | Owned detached paged `NormalBuf` without redundant full-width zero/default fill or byte rescan |
| Cell metadata ownership | `model.rs` (`Cell` / `CellExtra`) → `NormalBuf`, parser/writer (`ingest_*`), snapshot/renderer consumers | Cell reads and mutations via `Cell` accessors | `size_of::<Cell>() == 32 B`, O(1) refcounted `CellExtra` clones, and copy-on-write mutation isolation via `Arc::make_mut` |

## End-to-End Tests

### Height-only primary resize preserves content, anchors, and viewport policy
- **Given:** A primary `Terminal` with retained scrollback history, active live cursor, saved cursor, scrolled review offset, and command-tracker anchors.
- **When:** `Terminal::resize(new_rows, same_cols)` is called with both taller and shorter `new_rows` under `PullHistory` and `PreserveLiveTop`.
- **Then:** Result matches the full reflow reference path for grid contents, live/saved cursor positions, review offset, anchor resolution, and ADR 0075 history limits while bypassing full logical decode/repack.

### Shared `CellExtra` reflow preserves Unicode data and COW isolation
- **Given:** A primary `Terminal` containing combining marks, ZWJ emoji sequences, custom underline colors, and OSC 8 hyperlinks across 4,000+ history rows.
- **When:** `Terminal::resize` reflows the buffer and a cell sharing `Arc<CellExtra>` is subsequently mutated.
- **Then:** All reflowed cells retain identical text/metadata and equality semantics; mutating one cell affects only that cell; `size_of::<Cell>()` remains `32` bytes; `resize_unicode_*` and `ingest_*` metrics are recorded before/after.

### Simple unwrapped ASCII widen and narrow equivalence
- **Given:** A primary `Terminal` with 4,000 retained single-row ASCII lines at 160 columns.
- **When:** `PreparedPrimaryResize::prepare_geometry_with_limits` runs for both `160 → 200` (unwrapped) and `160 → 80` (narrowed) under `PullHistory` and `PreserveLiveTop`.
- **Then:** Detached output and `retained_history_bytes` match `primary_reflow::reference::prepare_geometry_with_limits` identically, with reduced allocation counts/bytes and lower latency reported by `primary_reflow::perf` and `allocation_probe`.

### Narrowing with history overflow matches ADR 0075 eviction and `head_truncated`
- **Given:** A primary `Terminal` with 16,000 retained history rows at 160 columns hitting ADR 0075 row or byte limits when narrowed to 80 columns.
- **When:** `Terminal::resize(24, 80)` executes.
- **Then:** Retained rows, `history_content_bytes`, `dropped_rows`, and `head_truncated` on a split leading logical line match the reference path while avoiding packing work for guaranteed-evicted prefix rows and eliminating rescanning in `evict_history_overflow`.

## Decisions

- **Choice:** Allow changing `Cell.extra` ownership from `Option<Box<CellExtra>>` to `Option<Arc<CellExtra>>` within `#377`, while keeping `size_of::<Cell>() == 32 B` and transactional `&self` detached preparation.
  - **Reason/source:** User decision during `/grimoire-refine` on 2026-12-24; directly targets the dominant remaining `resize_unicode_*` cost identified in PR #347 (`Cell::clone()` suffix allocations).
- **Choice:** Use profile-driven, one-ownership-path-at-a-time verification rather than a hard synthetic millisecond SLA.
  - **Reason/source:** User decision during `/grimoire-refine` on 2026-12-24, consistent with `#306` / PR #347 and `#377`'s scope.
- **Choice:** Separate multi-pane drag-resize coalescing, throttling, and scheduling from `#377` into [Issue #381](https://github.com/wangjq4214/harbor/issues/381) (linked to Roadmap #275 Phase 3).
  - **Reason/source:** User decision during `/grimoire-refine` on 2026-12-24; keeps `#377` strictly focused on `harbor-terminal` single-buffer resize/reflow performance.

## Test Plan

- **Benchmarks (same hardware, before/after per ownership path):**
  - `scripts/ci/performance_probe.rs` (`resize_*` including `resize_ascii_16000_80`, height-only resize case, `memory`, `ingest_*`).
  - `crates/harbor-terminal/src/primary_reflow/perf.rs` (`preparation_performance` with `allocation_probe`).
- **Correctness suites:**
  - `cargo test --workspace` (including `primary_reflow` reference-equivalence, anchor, Unicode, and new height-only / `Arc<CellExtra>` COW tests).
  - `./scripts/dev/test_pty.ps1` (ConPTY resize and live-top behavior).
- **Local quality gates:**
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - `cargo clippy --all-targets --all-features -- -D warnings`

## Out of Scope

- Multi-pane drag-resize coalescing, throttling, and server/client scheduling (tracked in [Issue #381](https://github.com/wangjq4214/harbor/issues/381)).
- Changing `size_of::<Cell>()` away from `32` bytes or redesigning the steady-state paged ring layout of `NormalBuf`.
- Non-transactional in-place buffer mutation during resize/reflow.
