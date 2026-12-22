# Bounded Scrollback Literal Search Latency

**Spec ID:** 0068
**Status:** Draft
**Date:** 2026-12-22
**Sources:** GitHub Issue #307 (`Optimize bounded scrollback literal search latency over large history`), PR #304 / #249 baseline ([`docs/developer/profiling.md`](../../docs/developer/profiling.md), [`scripts/ci/performance_probe.rs`](../../scripts/ci/performance_probe.rs)), [ADR 0075](../adr/0075-calibrated-history-and-text-unit-limits.md), [`crates/harbor-terminal/src/literal_search.rs`](../../crates/harbor-terminal/src/literal_search.rs), [`crates/harbor-terminal/src/read_model.rs`](../../crates/harbor-terminal/src/read_model.rs), [`crates/harbor-server/src/workspace/search.rs`](../../crates/harbor-server/src/workspace/search.rs), and settled conversation decisions (2026-12-22).

## Requirements

- **Latency goal:** Reduce bounded scrollback literal search latency over large retained history (4,000–16,000 rows) through non-breaking internal optimizations. Target `< 5 ms` median for 4,000-row `search_literal_hit_4000` and `search_literal_miss_4000` (well within the 16.6 ms 60 Hz frame budget) compared against the #249 / PR #304 baseline below:

  | Workload (`scripts/ci/performance_probe.rs`) | Baseline Median | Baseline p95 | Baseline Min | Baseline Max |
  | --- | ---: | ---: | ---: | ---: |
  | `search_literal_hit_4000` (4,000 history, periodic hits) | 27.624 ms | 30.348 ms | 20.013 ms | 30.348 ms |
  | `search_literal_miss_4000` (4,000 history, full scan miss) | 23.622 ms | 29.335 ms | 16.218 ms | 29.335 ms |

  Baseline environment: Windows 11 Pro `10.0.26300` · i5-13600KF (14C/20T) · `rustc 1.100.1` · release `pr_performance` (`SCHEMA = 3`, commit `ad4e949` in Issue #307; `docs/developer/profiling.md` records commit `64c63ad` for the same #249 baseline figures).

- **Cooperative and bounded execution:** Keep `SearchJob::step` cooperative, bounded to one `ReadBudget` page per step, and non-blocking for live typing in the search bar. Preserve `ReadBudget::default()` (`rows: 32`, `units: 1024`, `payload_bytes: 64 * 1024`), hard caps (`MAX_READ_ROWS = 128`, `MAX_READ_UNITS = 4096`, `MAX_READ_PAYLOAD_BYTES = 256 * 1024`), `MAX_QUERY_BYTES = 128`, `MAX_SEARCH_RESULTS = 1024`, `CANCEL_SCAN_BYTES = 256`, `MAX_LOGICAL_LINE_BYTES = 64 * 1024`, and [ADR 0075](../adr/0075-calibrated-history-and-text-unit-limits.md) history/text-unit limits.

- **Exact search, provenance, and cancellation semantics:**
  - Preserve exact streaming KMP semantics for case-sensitive literal search (overlapping occurrences, UTF-8 byte matching expanding outward to complete shared text units, deduplication of identical expanded ranges, soft-wrap joining, hard-break/empty-line reset, `<= 2` byte comparisons per input byte amortized) and existing `ScanMode::Regex` semantics (regex and case-insensitive literal search).
  - Preserve provenance, rebase, cancellation, and stale-content validation (`ContentVersion`, `AcceptedSearch`, `refresh_content_range`, `rebase_content_read`, `UnitTooLarge` / `InvalidContent` / `StaleContinuation` error handling, and `SearchWork` per-step accounting invariants checked by `literal_search` tests).
  - Keep the public `Terminal::read_content`, `Terminal::continue_content_read`, and `ReadPage` API backward-compatible and unchanged in behavior.

- **Measurement discipline:** Keep `scripts/ci/performance_probe.rs` (`SCHEMA = 3`) unchanged for direct before/after A/B comparison on identical hardware; profile over 4,000–16,000 retained rows (16,000-row timing recorded as supplemental local measurement if needed).

## Solution

Address the two compounding per-cell allocation hotspots inside `crates/harbor-terminal` without altering public APIs:

1. **Crate-internal zero-allocation bounded page/row reader** (`crates/harbor-terminal/src/read_model.rs`):
   - Add a `pub(crate)` bounded row/unit scanning entry point used by `SearchJob::step` instead of materializing `ReadPage` / `ReadFragment` / `Vec<ReadUnit>` (which currently allocates a heap `String` via `cell.raw_text()`, copies `TextStyle`, and clones `OwnedHyperlink` for every cell).
   - Reuse the exact same `ReadContinuation`, `ReadBudget` accounting (including hyperlink byte counts for `copied_payload_bytes` and `UnitTooLarge` checks), `RowProof` generation/revision checks, soft-wrap/hard-break boundary validation (`InvalidContent`), and `StaleContinuation` semantics.

2. **Deferred `ContentRange` materialization in `SearchJob`** (`crates/harbor-terminal/src/literal_search.rs`):
   - Replace per-unit `ContentRange` (`Vec<RowProof>`) allocations in `KmpState` (`RecentUnit`) and `RegexState` (`LineUnit`) with lightweight copyable unit/row descriptors (`RowProof`, `LogicalLineId`, `LogicalAtomOffset`, byte offset).
   - Materialize `ContentRange` only when an actual match is recorded, constructing single-row matches directly with one `RowProof` and deduplicating consecutive identical `RowProof`s for cross-row soft-wrapped matches without repeated `Vec<RowProof>` cloning during `range.join`.
   - Preserve `SearchWork` counters (`read_calls`, `rows_visited`, `copied_units`, `copied_payload_bytes`, `scanned_bytes`, `comparisons`, `range_refreshes`, `range_joins`) and `CANCEL_SCAN_BYTES` cooperative cancellation checks.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Internal bounded scan | `literal_search::SearchJob::step` → `read_model` crate-internal reader | `ReadScope` / `ReadContinuation`, `ReadBudget`, cancellation predicate | Bounded row/unit text traversal, exact budget/work counts, `RowProof`s, soft-wrap/hard-break boundaries, and `ReadError` semantics without `ReadUnit` / `String` / `TextStyle` / `OwnedHyperlink` allocation |
| Search acceptance & targeting | `LiteralSearch::{accept, target}` → `Terminal::{refresh_content_range, content_version}` | `SearchResults` / `AcceptedSearch` with `ContentRange` proofs | Generation/revision validation and refreshed `ContentRange` / `ActionTarget` without weakening provenance |
| Cooperative server scheduler | `harbor-server::workspace::search::ServerWorkspace::advance_search` → `SearchJob::step` | `ReadBudget::default()` one-page step per tick | Bounded non-blocking progression across scoped sessions |

## End-to-End Tests

### Large-history literal search hit & miss (`4,000` rows)
- **Given:** A headless `Terminal` populated with 4,000 history rows via `scripts/ci/performance_probe.rs`.
- **When:** `LiteralSearch` executes hit (`NEEDLE_HIT`) and miss (`NO_SUCH_TOKEN_ZZZZ`) queries with `ReadBudget::default()`.
- **Then:** Hit returns exact matches, miss returns empty results, both complete cleanly, and median latency targets `< 5 ms` on baseline-class hardware.

### Streaming KMP, Unicode, soft-wrap, and regex/case-insensitive equivalence
- **Given:** Retained terminal content containing multi-page soft wraps, overlapping occurrences, combining/ZWJ/wide clusters, meaningful blanks, and hard/empty line breaks.
- **When:** Case-sensitive literal (`ScanMode::Kmp`), case-insensitive literal, and regex (`ScanMode::Regex`) searches run across bounded pages.
- **Then:** Identical `ContentRange` offsets, deduplication, and `ActionTarget` navigation results are produced without crossing hard breaks or inventing capacity/wide-edge spaces.

### Cancellation, rebase, and stale-content safety
- **Given:** An active `SearchJob` facing mid-scan cancellation (including inside a single large unit at `CANCEL_SCAN_BYTES` boundaries), live output requiring `rebase_content_read` plus suffix proof refresh, CSI `3J`/eviction invalidating old ranges, or an oversized unit exceeding `ReadBudget::payload_bytes`.
- **When:** `SearchJob::step`, `LiteralSearch::accept`, or `LiteralSearch::target` executes.
- **Then:** Exact `SearchStatus`, `PartialReason` (including `ReadError::UnitTooLarge`), `Rejection`, and `SearchWork` invariants are preserved.

## Decisions

- **Choice:** Add a `pub(crate)` zero-allocation bounded reader in `read_model.rs` used by `SearchJob::step` and defer `ContentRange` materialization until match creation, keeping public `read_content` unchanged.
  - **Reason/source:** Settled user decision (2026-12-22); eliminates per-cell `String` / `TextStyle` / `OwnedHyperlink` and `Vec<RowProof>` heap allocations per 4,000-row scan without breaking public `read_model` APIs.
- **Choice:** Apply the internal reader and deferred `ContentRange` materialization to both `ScanMode::Kmp` and `ScanMode::Regex`.
  - **Reason/source:** Settled user decision (2026-12-22); shares the same seam and keeps case-insensitive/regex search aligned with KMP.
- **Choice:** Target `< 5 ms` median for 4,000-row `search_literal_hit_4000` and `search_literal_miss_4000`, keep `ReadBudget::default()` and `scripts/ci/performance_probe.rs` (`SCHEMA = 3`) unchanged, and keep all ADR 0075 / search hard bounds unchanged.
  - **Reason/source:** Settled user decision (2026-12-22); Issue #307 explicit non-goals; [ADR 0075](../adr/0075-calibrated-history-and-text-unit-limits.md).

## Test Plan

- Run `pr_performance` (`scripts/ci/performance_probe.rs`) before and after on identical hardware and release profile, documenting `search_literal_hit_4000` and `search_literal_miss_4000` (plus optional 16,000-row supplemental local measurement).
- Run `cargo test -p harbor-terminal literal_search`, `cargo test -p harbor-terminal read_model`, and `cargo test -p harbor-server search` (or `cargo test --workspace`) to verify zero semantic, cancellation, provenance, or `SearchWork` regressions.
- Run `pwsh -NoProfile -File scripts/dev/check_quick.ps1` before closing.

## Out of Scope

- Relaxing [ADR 0075](../adr/0075-calibrated-history-and-text-unit-limits.md) history/text-unit limits, `MAX_QUERY_BYTES` (128), `MAX_SEARCH_RESULTS` (1024), or `ReadBudget` hard caps.
- Weakening provenance, cancellation, or stale-content validation (`ContentVersion`, `AcceptedSearch`, `refresh_content_range`).
- Changing the public `Terminal::read_content` / `ReadPage` / `ReadUnit` API or `ReadBudget::default()`.
- Changing `scripts/ci/performance_probe.rs` `SCHEMA = 3` probe structure.
