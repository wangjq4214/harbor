# Bounded Case-Insensitive and Regex Search Engine

**Ticket ID:** T0001
**Source:** [Spec 0069](../../spec/0069-enhanced-scrollback-search.md), GitHub Issue #251
**Status:** Todo

## Goal

Extend `harbor-terminal`'s bounded cooperative scrollback search with `SearchOptions` (Unicode case-insensitive `Aa` and capped linear-time regex `.*` via `regex-automata` / `regex`), preserving N08 literal defaults, hard query/result/line-buffer caps, zero-width safety, cooperative cancellation, and stale-target revalidation.

## Affected Surfaces

- `Cargo.toml` and `crates/harbor-terminal/Cargo.toml` — add `regex-automata` (or `regex`) workspace dependency with minimal required features.
- `crates/harbor-terminal/src/literal_search.rs` — `SearchOptions`, `QueryError::InvalidRegex` / `RegexTooLarge`, bounded logical-line scan buffer, Unicode case-folding, capped linear-time regex matching, zero-width guard, single-logical-line hard-break reset.
- `crates/harbor-terminal/src/literal_search/tests.rs` — focused unit tests for bounds, regex safety, Unicode folding, cancellation, and stale-target gates.

## Approach

- Keep existing `LiteralSearch::start` defaults compatible (case-sensitive literal) and introduce `SearchOptions { case_sensitive: bool, regex: bool }` (defaulting to `case_sensitive: true, regex: false`) with an options-accepting start API.
- Compile regex patterns with strict size limits (pattern/NFA/DFA bounds) using `regex-automata` or `regex` so matching is guaranteed linear-time with no backtracking / no ReDoS. Return `QueryError::InvalidRegex` or `QueryError::RegexTooLarge` on invalid or oversized patterns without disturbing prior unrelated state.
- Apply Unicode case-folding when `case_sensitive == false` in both literal and regex modes.
- Join soft-wrapped fragments and page continuations into a bounded logical-line scan buffer; reset the matcher on `FragmentEnd::HardBreak` and `FragmentEnd::RetainedEnd`. If a single logical line exceeds the scan buffer cap, report a `Partial` reason rather than allocating unboundedly.
- Skip/advance safely on zero-width regex matches so empty `ContentRange`s are never emitted and scanning always makes forward progress.
- Preserve `MAX_QUERY_BYTES` (128), `MAX_SEARCH_RESULTS` (1024), one `ReadBudget` page per `step`, `CANCEL_SCAN_BYTES` (256) cancellation checks, provenance checks, and `accept`/`target` revalidation.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0002 (server cooperative scheduler and IPC v13 status/error DTOs depend on `SearchOptions` and `QueryError` variants).
- **Coordination risks:** Existing callers in `crates/harbor-app/src/search.rs` and `crates/harbor-server/src/workspace/commands.rs` call `LiteralSearch::start`; preserve compatibility or keep a minimal wrapper until T0002/T0003 wire options.

## Acceptance

- [ ] `SearchOptions` defaults match N08 behavior (exact, case-sensitive literal search).
- [ ] Unicode case-insensitive literal and regex searches match expected variants across soft wraps and page boundaries, and reset at hard breaks.
- [ ] Invalid regex syntax returns `QueryError::InvalidRegex` and oversized/complex patterns exceeding automaton limits return `QueryError::RegexTooLarge` without panicking or ReDoS stalls.
- [ ] Zero-width regex matches (e.g., `^`, `$`, `a*`) never emit empty `ContentRange`s or loop infinitely.
- [ ] `MAX_QUERY_BYTES`, `MAX_SEARCH_RESULTS`, and logical-line scan buffer caps are enforced (oversized logical line reports `Partial`).
- [ ] Cancellation during read/scan stops cleanly, and `accept`/`target` reject stale provenance or mutated text.
- [ ] Unit tests in `crates/harbor-terminal` pass (`cargo test -p harbor-terminal`).

## Out of Scope

- Cross-line regex matching across hard line breaks.
- IPC protocol changes, server scheduling, or UI changes (handled by T0002/T0003).
