# Enhanced Scrollback Search

**Source:** [Spec 0069](../../spec/0069-enhanced-scrollback-search.md), GitHub Issue #251
**Ticket folder:** `.grimoire/ticket/0002-enhanced-scrollback-search/`

## Overview

Extend bounded literal scrollback search (N08) across the full client-server stack with Unicode case-insensitive matching (`Aa`), capped linear-time regex search (`.*` via `regex-automata` / `regex`, no ReDoS), and three-way cross-pane/tab scope navigation (`CurrentPane` → `CurrentTab` → `AllTabs`). Preserve hard query/result/line-buffer caps, cooperative stepping without blocking UI/server/PTY reader threads, immediate cancellation, and stale-target revalidation.

## Delivery Surfaces

- **Terminal core (`harbor-terminal`, `Cargo.toml`):** `regex-automata` / `regex` workspace dependency, `SearchOptions`, bounded Unicode case-folding, capped linear-time single-logical-line regex, `QueryError::InvalidRegex` / `RegexTooLarge`, zero-width safety, unit tests.
- **IPC & server daemon (`harbor-ipc`, `harbor-server`):** `PROTOCOL_VERSION` 12 → 13 DTOs/codec, cooperative tick-driven multi-pane/tab search scheduling, global 1024 match cap, real `Next`/`Previous` wrap & scroll, cross-pane/tab focus switch with collapsed tab-group auto-expansion.
- **Client routing, app state, widget icons & UI (`harbor-app`, `harbor-app-ui`, `harbor-widget`, `src/remote_session`):** `LucideIcon` bundled vector icons for case-sensitive/regex/scope controls, `AppCommand` toggles/cycle (`SearchToggleCaseSensitive`, `SearchToggleRegex`, `SearchCycleScope`), `SearchUiState`, `TabManager` parity, `search_bar.rs` icon-only `IconButton` + `Tooltip` controls (`view!`), popup-preserving cross-pane navigation, multi-pane highlights, inline error/partial/busy status, unit & GPU tests.
- **Documentation & verification:** `docs/app/commands.md`, `docs/zh-CN/app/commands.md`, `docs/verification/` interactive Windows GUI evidence, Issue #251 quality gates.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Server cooperative scheduler and IPC v13 status/error DTOs require `SearchOptions`, `QueryError::InvalidRegex`/`RegexTooLarge`, and bounded regex/case-folding stepping from `harbor-terminal` |
| T0002 | T0003 | `src/remote_session` IPC v13 wiring, multi-pane highlights, and search-bar toggle commands consume v13 messages and server-driven navigation/status semantics |
| T0003 | T0004 | User documentation, interactive Windows GUI evidence, and final quality gates require all delivered behavior across terminal, server, and UI |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0002, T0003 | IPC v13 contract stability (`crates/harbor-ipc/src/protocol.rs`) | Freeze DTO/codec shape in T0002 before wiring `src/remote_session` and `harbor-app-ui` in T0003. |
| T0001, T0003 | Shared `SearchOptions` and `QueryError` types from `harbor-terminal` | Keep `LiteralSearch` default behavior backwards-compatible for existing callers until T0003 updates `TabManager` parity. |

## Recommended Order

1. `T0001` — `harbor-terminal` bounded case-insensitive & linear-time regex engine + unit tests.
2. `T0002` — `harbor-ipc` v13 DTOs/codec + `harbor-server` cooperative multi-pane/tab search and navigation.
3. `T0003` — `harbor-app` commands & `TabManager` parity, `harbor-app-ui` `search_bar.rs` toggles, `src/remote_session` IPC v13 wiring, unit & GPU tests.
4. `T0004` — EN/ZH `commands.md`, interactive Windows GUI evidence under `docs/verification/`, and full Issue #251 quality gates.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-bounded-case-insensitive-and-regex-search-engine.md](./T0001-bounded-case-insensitive-and-regex-search-engine.md) | `harbor-terminal` Unicode case-insensitive literal & capped linear-time regex engine with full bounds/safety unit tests |
| T0002 | [T0002-ipc-v13-and-server-cooperative-multi-pane-search.md](./T0002-ipc-v13-and-server-cooperative-multi-pane-search.md) | `harbor-ipc` v13 and `harbor-server` cooperative multi-pane/tab search, global 1024 cap, real `Next`/`Previous` wrap & focus switching |
| T0003 | [T0003-search-bar-toggles-commands-and-client-wiring.md](./T0003-search-bar-toggles-commands-and-client-wiring.md) | `harbor-widget` `LucideIcon` icons, `search_bar.rs` icon-only `IconButton` + `Tooltip` controls, `AppCommand`s, `TabManager` parity, `src/remote_session` IPC v13 wiring, and UI/GPU tests |
| T0004 | [T0004-docs-and-windows-gui-verification.md](./T0004-docs-and-windows-gui-verification.md) | EN/ZH command docs, interactive Windows GUI evidence under `docs/verification/`, and full Issue #251 quality gates |
