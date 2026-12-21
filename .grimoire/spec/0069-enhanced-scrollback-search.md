# Enhanced Scrollback Search (Case-Insensitive, Regex, and Cross-Pane/Tab Navigation)

**Spec ID:** 0069
**Status:** Draft
**Date:** 2026-12-21
**Sources:** GitHub Issue #251 (`[N17] Enhanced scrollback search (case-insensitive, regex, and cross-pane options)`), [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0077](../adr/0077-extensible-exclusive-application-popups.md), [ADR 0113](../adr/0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)

## Requirements

- **Bounded case-insensitive & linear-time regex engine (`harbor-terminal`):**
  - Extend the bounded scrollback search API (`crates/harbor-terminal/src/literal_search.rs`) with `SearchOptions { case_sensitive: bool, regex: bool }`, defaulting to case-sensitive literal matching so existing N08 behavior is preserved.
  - Introduce `regex-automata` (or `regex`) with strict compile-time and automaton-size caps to guarantee linear-time matching with no backtracking and no ReDoS.
  - Support Unicode case-folding for case-insensitive (`Aa`) matching in both literal and regex modes.
  - Match within a single logical line: soft wraps and read-model page continuations join into one logical line; hard breaks (`FragmentEnd::HardBreak` and `FragmentEnd::RetainedEnd`) reset matcher state.
  - Preserve existing hard bounds: `MAX_QUERY_BYTES` (128 UTF-8 bytes), `MAX_SEARCH_RESULTS` (1024 matches), and one `ReadBudget` page per cooperative step. Add a bounded logical-line scan buffer for regex/Unicode folding so exceeding the cap marks coverage `Partial` rather than allocating unboundedly.
  - Zero-width regex matches must never emit empty `ContentRange`s or cause infinite loops.
  - Invalid or oversized regex patterns yield a structured `QueryError` (`InvalidRegex` / `RegexTooLarge`) without mutating or cancelling unrelated state unexpectedly.
  - Preserve query provenance gating, cooperative cancellation (`CANCEL_SCAN_BYTES` and atomic token checks), and stale-target revalidation (`accept` / `target` refreshing `ContentRange` proofs against the live `ContentVersion`).
- **Three-way cross-pane / cross-tab scope and navigation:**
  - Provide a three-way scope cycling through `CurrentPane` (default) → `CurrentTab` (all panes in the active tab) → `AllTabs` (all panes across the workspace).
  - Order matches deterministically: tab-rail order → pane layout order within a tab → row/column order within a pane.
  - Enforce a global bounded cap of 1024 total matches across scoped panes (reporting `partial/limited` when hit), stepping cooperatively across panes without blocking UI, server, or PTY reader threads.
  - `Next` / `Previous` wraps across scoped matches, scrolling the target terminal to the revalidated `ActionTarget`, switching the active pane/tab when crossing a pane or tab boundary, and auto-expanding any collapsed tab group containing the target tab ([ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)).
  - Programmatic cross-pane/tab navigation keeps the search popup open (does not cancel the active search). Session close or replacement cancels or prunes stale targets cleanly.
  - Project accepted match highlights onto all visible panes in the active tab that contain matches.
- **Client-server IPC v13 & cooperative server search (`harbor-ipc`, `harbor-server`, `src/remote_session`):**
  - Bump `harbor-ipc` `PROTOCOL_VERSION` from `12` to `13` to carry `SearchOptions`, `SearchScope` (`CurrentPane` / `CurrentTab` / `AllTabs`), search status/error (`InvalidRegex`, `RegexTooLarge`, `Partial`, `Searching`, etc.), and multi-session match spans / active match target.
  - Replace `harbor-server`'s synchronous `while job.step(...)` loop and ignored `_step` parameter in `crates/harbor-server/src/workspace/commands.rs` with cooperative host-ticked search scheduling, real `Next` / `Previous` stepping and scrolling, and cross-pane/tab focus switching (with collapsed tab-group auto-expansion).
  - Wire `src/remote_session` to IPC v13 while keeping `crates/harbor-app/src/search.rs` (`TabManager`) in parity for headless/local tests.
- **Search bar UI & commands (`harbor-app`, `harbor-app-ui`, `harbor-widget`):**
  - Render all search-bar controls (case-insensitive toggle, regex toggle, 3-way scope cycle, and existing previous/next/close buttons) as compact icon-only `harbor_widget::IconButton`s wrapped in `harbor_widget::Tooltip` showing clear hover tips that reflect active/current state (e.g., match case, regular expression, and current scope `Current pane` / `Current tab` / `All tabs`), using `.selected(bool)` for active toggle states. Extend `harbor_widget::LucideIcon` with bundled vector icons for case-sensitive, regex, and scope controls.
  - Compose the updated `crates/harbor-app-ui/src/search_bar.rs` with `harbor_widget::view!` ([ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)) and existing glass/icon-button styling ([ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md)), preserving exclusive `PopupSlot` semantics ([ADR 0077](../adr/0077-extensible-exclusive-application-popups.md)).
  - Register toggle/cycle `AppCommand`s (`SearchToggleCaseSensitive`, `SearchToggleRegex`, `SearchCycleScope`) for UI, palette, and keybinding dispatch ([ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md)), unbound globally by default to avoid terminal key conflicts.
  - Display inline status for `Invalid regex`, `partial/limited`, `Searching…` (after the existing 200ms delay), and `current / total` without crashing or clearing user query input.
- **User documentation & verification:**
  - Update [commands.md](../../docs/app/commands.md) and [zh-CN commands.md](../../docs/zh-CN/app/commands.md) only for delivered behavior.
  - Record interactive Windows GUI verification evidence under `docs/verification/`.

## Solution

Extend the GPU-independent search engine in `harbor-terminal` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)) with bounded Unicode case-folding and capped linear-time regex matching (`regex-automata` / `regex`) over single logical lines while keeping provenance, cancellation, and result-cap invariants intact. Bump `harbor-ipc` to `PROTOCOL_VERSION = 13` so `harbor-server` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)) owns cooperative multi-pane/tab search scheduling, `Next`/`Previous` navigation, scrolling, and focus transitions (including expanding collapsed tab groups per [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)), broadcasting multi-session match spans and status back to `src/remote_session`. Surface `Aa`, `.*`, and 3-way scope toggles in `harbor-app-ui` ([ADR 0113](../adr/0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md)) with `harbor_widget::view!` ([ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)), and keep `harbor-app`'s local `TabManager` search path in parity for headless tests.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Bounded search engine | `harbor-terminal` (`crates/harbor-terminal/src/literal_search.rs`) | Query (`<= 128` UTF-8 bytes), `SearchOptions`, `ReadScope`, `ReadBudget`, live `Terminal` | Cooperative single-page `step`, bounded Unicode case-insensitive literal and capped linear-time regex matching, `QueryError::InvalidRegex` / `RegexTooLarge`, atomic cancellation, `accept`/`target` revalidation |
| IPC v13 & server scheduler | `harbor-ipc` (`lib.rs`, `protocol.rs`, `codec.rs`) ↔ `harbor-server` (`crates/harbor-server/src/workspace/commands.rs` & runtime tick) | Query text, `SearchOptions`, `SearchScope`, optional `SearchStepDto`, live session/tab/group topology | Cooperative tick-driven scanning across `CurrentPane` / `CurrentTab` / `AllTabs`, global 1024 match cap, real `Next`/`Previous` wrap & scroll, focus switch + collapsed-group expansion, multi-session match spans and structured status/error |
| Client routing & local parity | `src/remote_session/commands.rs` & `crates/harbor-app/src/search.rs` / `command.rs` | UI toggles, query edits, `Next`/`Previous`, IPC v13 `SearchMatches` / status updates | Popup-preserving cross-pane navigation, visible-pane highlight projection, `AppCommand` dispatch (`SearchToggleCaseSensitive`, `SearchToggleRegex`, `SearchCycleScope`), headless `TabManager` parity |
| Search bar presentation | `harbor-app-ui/src/search_bar.rs` & `harbor-widget` (`LucideIcon`, `IconButton`, `Tooltip`) | `SearchUiState` (query, options, scope, status) and `WorkspaceUiController` | `view!`-composed overlay with icon-only `IconButton`s (`.selected(bool)` for toggles), `Tooltip` hover tips reflecting state/scope, bundled `LucideIcon` vector artwork, inline status/error slot, and exclusive `PopupSlot` lifecycle |
| User documentation & evidence | `docs/app/commands.md`, `docs/zh-CN/app/commands.md`, `docs/verification/` | Delivered commands, toggles, scopes, and verified Windows GUI runs | Accurate EN/ZH command reference and interactive GUI verification record |

## End-to-End Tests

### Case-insensitive matching, bounded regex, and invalid/oversized pattern safety
- **Given:** A session containing mixed-case ASCII/Unicode text, soft-wrapped lines, and hard line breaks.
- **When:** The user enables `Aa` and searches in literal mode, then enables `.*` with a valid regex, a zero-width regex (e.g., `^` or `a*`), an invalid regex (e.g., `[unclosed`), and a pattern exceeding compile/automaton limits.
- **Then:** `Aa` matches Unicode case variants across soft wraps without crossing hard breaks; valid regex matches within a single logical line; zero-width regexes never emit empty ranges or hang; invalid/oversized patterns show inline error status (`Invalid regex` / size error), clear stale highlights, retain the editable query text, and keep the UI/server responsive.

### Three-way scope cycling and cross-pane/tab navigation
- **Given:** Multiple tabs (including a tab inside a collapsed tab group) and split panes each containing matches.
- **When:** The user opens search (`CurrentPane`), cycles scope to `CurrentTab`, then to `AllTabs`, and presses `Next` / `Previous` across pane and tab boundaries.
- **Then:** Match order follows tab-rail → pane layout → row/column order; visible panes in the active tab display highlights; crossing a pane/tab boundary switches focus, scrolls to the revalidated match, auto-expands the collapsed tab group, wraps at both ends, and keeps the search popup open.

### Cooperative stepping, cancellation, and stale-target rejection under live output
- **Given:** A large multi-pane scrollback receiving live PTY output while a search is running or displaying matches.
- **When:** The search advances cooperatively across ticks, exceeds the global 1024 match cap or logical-line buffer cap, is cancelled/closed, or navigates after the matched text is mutated or the owning session is closed/replaced.
- **Then:** No single UI/server/reader turn performs an unbounded full-history scan; hitting the match or line-buffer cap reports `partial/limited`; cancelling immediately clears decorations and reclaims bounded job state on the next step/drop; mutated or closed targets fail revalidation without scrolling or focusing a stale location.

### Client-server IPC v13 roundtrip and multi-pane highlights
- **Given:** A connected `harbor` frontend and `harbor-server` daemon negotiating `PROTOCOL_VERSION = 13`.
- **When:** The client toggles `Aa`/`.*`/scope, submits a query, and triggers `Next`/`Previous`.
- **Then:** `harbor-server` schedules cooperative search work, sends multi-session match spans and status back over IPC v13, projects highlights onto all matching visible panes in the active tab, and switches active pane/tab when stepping across boundaries.

## Decisions

- **Choice:** Deliver full-stack support across `harbor-terminal`, `harbor-ipc`, `harbor-server`, `harbor-app`, `harbor-app-ui`, and `src/remote_session`, replacing `harbor-server`'s synchronous search loop and ignored `_step`.
  - **Reason/source:** Confirmed by the user during `grimoire-refine`; production runs client-server ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
- **Choice:** Add `regex-automata` (or `regex`) with strict compile/automaton size caps, Unicode case-folding, and single-logical-line matching (hard breaks reset the matcher).
  - **Reason/source:** Confirmed by the user during `grimoire-refine`; satisfies Issue #251's bounded linear-time, no-ReDoS requirement inside `harbor-terminal` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)).
- **Choice:** Three-way scope cycle: `CurrentPane` (default) → `CurrentTab` → `AllTabs`, with deterministic rail/pane/row/col ordering, global 1024 match cap, and collapsed tab-group auto-expansion on navigation.
  - **Reason/source:** Confirmed by the user during `grimoire-refine`; aligns with vertical tab group behavior ([ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)).
- **Choice:** Bump `harbor-ipc` `PROTOCOL_VERSION` from `12` to `13`.
  - **Reason/source:** Required to transport `SearchOptions`, `SearchScope`, structured search status/error, and multi-session match spans/targets between `harbor-server` and `harbor` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
- **Choice:** Render all search-bar controls as icon-only `harbor_widget::IconButton`s (`.selected(bool)` for toggle highlight) wrapped in `harbor_widget::Tooltip` hover tips reflecting current state/scope, adding the missing bundled vector icons to `harbor_widget::LucideIcon`.
  - **Reason/source:** Confirmed by the user during `grimoire-refine`; `harbor-widget` already provides `IconButton::selected` and `Tooltip`.
- **Provisional assumptions (low-risk, reversible):**
  - Search toggles (`Aa`, `.*`, scope) reset to defaults (`case_sensitive = true`, `regex = false`, `scope = CurrentPane`) when search is opened from a closed state.
  - `SearchToggleCaseSensitive`, `SearchToggleRegex`, and `SearchCycleScope` are unbound globally by default to avoid terminal key conflicts.
  - Invalid/oversized regex displays inline status (e.g., `Invalid regex`) and clears highlights while keeping the query editable.
  - The search bar widens modestly as needed to fit `Aa`, `.*`, scope button, input, status slot, and navigation/close buttons without shrinking the editable query or status slot into unreadability.

## Test Plan

- **Unit tests:**
  - `harbor-terminal`: Unicode case-insensitive literal & regex matching, soft-wrap joining & hard-break reset, `MAX_QUERY_BYTES` / `MAX_SEARCH_RESULTS` / logical-line buffer caps, automaton size limit (`RegexTooLarge`), invalid syntax (`InvalidRegex`), zero-width match safety, cancellation (`CANCEL_SCAN_BYTES`), stale-target revalidation.
  - `harbor-ipc` & `harbor-server`: v13 handshake and codec roundtrips, cooperative multi-pane/tab stepping, global 1024 cap, deterministic rail/pane/row/col ordering, real `Next`/`Previous` wrapping & scrolling, cross-pane/tab focus switch with collapsed tab-group expansion, cancellation and session-close pruning.
  - `harbor-app`, `harbor-app-ui`, & `src/remote_session`: `AppCommand` dispatch and palette registration, `TabManager` parity, popup-preserving programmatic navigation, multi-pane highlight projection, inline `Invalid regex` / `partial/limited` / 200ms `Searching…` status rendering.
- **GPU/UI tests (when `search_bar.rs` rendering changes):**
  `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`
- **Interactive Windows GUI verification evidence:** Capture and record under `docs/verification/` demonstrating `Aa`, `.*`, invalid/oversized regex feedback, 3-way scope cycling, cross-pane/tab jumping (including a collapsed tab group), and multi-pane highlights.
- **Quality gates (from Issue #251 & repo baseline):**
  - `cargo fmt --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `python scripts/check_docs.py`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`

## Out of Scope

- Unbounded full-history scans that block UI, server, or PTY reader threads.
- Backtracking regex engines or unbounded regex compilation/automata.
- Cross-line regex matching across hard line breaks (`\n`).
- Persistent search history or saved search option profiles across application restarts.
