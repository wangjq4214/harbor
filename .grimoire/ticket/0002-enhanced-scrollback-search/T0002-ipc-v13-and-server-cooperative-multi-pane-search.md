# IPC v13 and Server Cooperative Multi-Pane Search

**Ticket ID:** T0002
**Source:** [Spec 0069](../../spec/0069-enhanced-scrollback-search.md), GitHub Issue #251
**Status:** Todo

## Goal

Bump `harbor-ipc` from `PROTOCOL_VERSION = 12` to `13` and replace `harbor-server`'s synchronous single-session search loop (which currently ignores `_step`) with a cooperative, tick-driven multi-pane/tab search scheduler supporting `CurrentPane`, `CurrentTab`, and `AllTabs`, a global 1024 match cap, real `Next`/`Previous` wrapping and scrolling, cross-pane/tab focus switching, and collapsed tab-group auto-expansion.

## Affected Surfaces

- `crates/harbor-ipc/src/lib.rs`, `protocol.rs`, `codec.rs` (and codec tests) — `PROTOCOL_VERSION = 13`, `SearchOptionsDto`, `SearchScopeDto`, `SearchStatusDto` / error states, multi-session match spans and active match target DTOs.
- `crates/harbor-server/src/workspace/commands.rs` (and workspace search/runtime tick module) — cooperative search scheduler, deterministic rail → pane layout → row/column ordering, global 1024 match cap, real `Next`/`Previous` stepping + terminal scrolling + focus switching + collapsed tab-group auto-expansion, cancellation and session-close pruning.
- `crates/harbor-server/src/workspace/tests.rs` — focused tests for cooperative stepping, scope ordering, match caps, wrapping, focus switching, group expansion, cancellation, and stale-target guards.

## Approach

- Bump `PROTOCOL_VERSION` from `12` to `13` and extend `ClientMessage::SearchQuery` and `ServerMessage::SearchMatches` (or companion DTOs) with options (`case_sensitive`, `regex`), scope (`CurrentPane`, `CurrentTab`, `AllTabs`), structured status/error (`Idle`, `Searching`, `Complete`, `Partial`, `InvalidRegex`, `RegexTooLarge`, `TooLong`), active match `(session_id, index)`, total count, and per-session projected highlight spans.
- Remove the blocking `while job.step(&session.terminal) == SearchStatus::Running {}` loop in `crates/harbor-server/src/workspace/commands.rs`. Advance at most one cooperative search page per server tick without blocking PTY readers or unrelated event handling.
- Enumerate target sessions in deterministic order: tab-rail order → pane layout order within each tab → row/column order within each pane. Enforce a global cap of `MAX_SEARCH_RESULTS` (1024) matches across scoped panes, surfacing `Partial` when capped.
- Honor `SearchStepDto::Next` / `Previous` with wrap-around across all accepted matches in scope: revalidate the `ActionTarget` against the live terminal before scrolling, switch active tab/pane when crossing boundaries, and auto-expand collapsed tab groups containing the target tab ([ADR 0123](../../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)).
- Cancel or prune stale search state immediately on explicit close/clear, new query/options/scope, or owning session close/replacement.

## Dependencies and Coordination

- **Blocked by:** T0001 (requires `SearchOptions`, `QueryError::InvalidRegex`/`RegexTooLarge`, and bounded stepping from `harbor-terminal`).
- **Blocks:** T0003 (`src/remote_session` IPC v13 client wiring and UI toggles depend on the finalized v13 protocol and server navigation behavior).
- **Coordination risks:** Update all IPC v13 message constructors and codec roundtrip tests cleanly; coordinate DTO naming so T0003 can consume them directly.

## Acceptance

- [ ] `harbor-ipc` `PROTOCOL_VERSION` is `13`, and handshake + codec roundtrip tests cover all new search DTOs/enums.
- [ ] `harbor-server` never runs an unbounded synchronous `while job.step(...)` scan on query input; cooperative ticks advance bounded work across `CurrentPane`, `CurrentTab`, and `AllTabs`.
- [ ] Match ordering follows tab-rail → pane layout → row/column order, and the global 1024 match cap reports `Partial` status.
- [ ] `Next` / `Previous` wraps across panes and tabs, scrolls the target terminal to the revalidated match, switches active pane/tab, and auto-expands collapsed tab groups.
- [ ] Invalid/oversized regex reports structured error status and clears highlights without crashing.
- [ ] Mutated text, session close, or explicit cancellation prevents stale navigation and clears stale highlights.
- [ ] `cargo test -p harbor-ipc -p harbor-server` passes.

## Out of Scope

- Client UI controls and `TabManager` local parity (handled by T0003).
- Docs and interactive Windows GUI evidence (handled by T0004).
