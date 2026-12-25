# In-Scratchpad Scrollback Search (Ctrl+F)

**Spec ID:** 0088
**Status:** Draft
**Date:** 2026-12-25
**Sources:** [Issue #363](https://github.com/wangjq4214/harbor/issues/363), [Issue #275](https://github.com/wangjq4214/harbor/issues/275), [Issue #296](https://github.com/wangjq4214/harbor/issues/296), User clarification conversation (2026-12-25), [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md), [ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0077](../adr/0077-extensible-exclusive-application-popups.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)

## Requirements

1. **Scratchpad-scoped `Ctrl+F` / Find targeting and focus return:**
   - When the floating scratchpad terminal is expanded and has a live session, invoking `AppCommand::SearchOpen` (`Ctrl+F` or Command Palette `Find`) opens search targeting the scratchpad session rather than the underlying main workspace pane.
   - `AppCommand::SearchOpen` uses `AvailabilityPolicy::ActiveTerminal` in [crates/harbor-app/src/command/registry.rs](../../crates/harbor-app/src/command/registry.rs) (default shortcut `Ctrl+Shift+F`, customizable to `Ctrl+F`), and `SearchOpen`-gated shortcuts (`F3` / `Shift+F3`, `SearchClose`, etc.) check `scratchpad.is_search_open()` when the scratchpad is expanded rather than the main workspace `PopupSlot`.
   - While scratchpad search is open and the scratchpad is expanded, `SearchChanged`, `SearchNext`, `SearchPrevious`, `SearchToggleCaseSensitive`, `SearchToggleRegex`, and `SearchClose` route to the scratchpad search state.
   - Closing scratchpad search (`Esc`, Close button, or `SearchClose`) clears scratchpad highlight spans, cancels the server-side scratchpad search, and returns keyboard focus cleanly to `scratchpad.focus_handle()` (the scratchpad PTY).
   - `SearchCycleScope` is a no-op for scratchpad search; scratchpad search always runs in `SearchScope::CurrentPane` against the scratchpad session alone.

2. **Search modes, match navigation, status, and viewport highlights:**
   - Supports literal (default, case-sensitive), case-insensitive toggle (`CaseSensitive`), and regular expression toggle (`Regex`).
   - Reuses `harbor-server`'s bounded scrollback search (`LiteralSearch`, `SearchJob`, `MAX_QUERY_BYTES`, `MAX_SEARCH_RESULTS` in [crates/harbor-server/src/workspace/search.rs](../../crates/harbor-server/src/workspace/search.rs)) and existing error/status presentation (`No Result`, `Searching…`, `N / M`, `Invalid regex`, `Regex too large`, `Query exceeds 128 UTF-8 bytes`).
   - Supports next/previous match navigation (`Enter` / `Shift+Enter`, `F3` / `Shift+F3`, Prev/Next buttons), scrolling the scratchpad viewport to the active match and rendering match highlight spans inside the scratchpad terminal surface without switching or disturbing the active main-workspace tab or pane.

3. **Floating overlay anchoring, adaptive width, and non-collapse behavior:**
   - Render the scratchpad search bar as a floating overlay anchored at the top-right inside the scratchpad terminal area (inside `floating_window` and guarded by `scratchpad-window-click-guard` in [crates/harbor-app-ui/src/scratchpad.rs](../../crates/harbor-app-ui/src/scratchpad.rs)), mirroring the main workspace's top-right `search_bar` glass presentation ([crates/harbor-app-ui/src/search_bar.rs](../../crates/harbor-app-ui/src/search_bar.rs), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md)) and composed with `harbor_widget::view!` ([ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)).
   - Omit/hide the multi-pane scope cycle button (`CurrentPane` / `CurrentTab` / `AllTabs`).
   - Size the search bar adaptively to fit within the scratchpad floating window width (down to `SCRATCHPAD_MIN_WIDTH = 320.0` dp in [crates/harbor-app/src/scratchpad.rs](../../crates/harbor-app/src/scratchpad.rs)), clamped with inner inset so it never overflows or clips outside the floating window while capping at the standard compact width on wider scratchpads.
   - Clicking, typing, toggling options, or clicking Prev/Next/Close inside the scratchpad search bar must not hit `ModalBarrier` or trigger outside-click collapse (`MinimizeScratchpad`) of the floating scratchpad.

4. **Strict isolation from main workspace search state:**
   - Opening, editing, navigating, or closing scratchpad search must not disturb any active main workspace search state (query text, options, scope, match counts, active match index, highlight spans, or `PopupSlot` occupation).
   - `PopupSlot` remains single-slot exclusive for main workspace popups ([ADR 0077](../adr/0077-extensible-exclusive-application-popups.md)); scratchpad search state lives independently on `ScratchpadController` (with its own `FocusHandle`), and `ServerWorkspace` maintains an independent `scratchpad_search: WorkspaceSearch` alongside the main workspace `search: WorkspaceSearch`.
   - Reuse existing `ClientMessage::SearchQuery` and `ServerMessage::SearchMatches` in [crates/harbor-ipc/src/protocol/session.rs](../../crates/harbor-ipc/src/protocol/session.rs) (both already carry `session_id: SessionIdDto`); route server queries and client `SearchMatches` responses by matching `session_id == scratchpad_session_id` without bumping `harbor-ipc` `PROTOCOL_VERSION`.

5. **Scratchpad lifecycle cleanup (minimize, close, promote, reset, exit):**
   - Minimizing the scratchpad (via outside click on `ModalBarrier`, `Ctrl+Shift+J` / `ToggleScratchpad`, or the header Minimize button) automatically closes scratchpad search, cancels the server-side scratchpad search, and clears scratchpad highlight spans so re-expanding starts with a clean search state.
   - Closing the scratchpad (`CloseScratchpad`), shell exit (`remove_session_pane`), promoting the scratchpad to a regular tab (`PromoteScratchpadToTab`), or resetting the scratchpad terminal (`ResetTerminal` while expanded) also closes scratchpad search, cancels server-side scratchpad search, and clears scratchpad highlights without affecting main workspace search.

6. **Unit and UI integration test coverage:**
   - Add server unit tests in [crates/harbor-server/src/workspace/tests.rs](../../crates/harbor-server/src/workspace/tests.rs) covering independent scratchpad vs. main workspace search state, literal/case-insensitive/regex matching, next/previous navigation without changing active tab/pane, and pruning/cancellation on close or promote.
   - Add UI/controller tests in `crates/harbor-app` and `crates/harbor-app-ui` covering `Ctrl+F` focus scoping, adaptive top-right search bar layout without the scope button, non-collapse when interacting with the search bar, clean focus return to scratchpad PTY on close, and search closure/cleanup on minimize.

## Solution

Keep scratchpad search completely isolated from main workspace search across server, client state, and overlay layers without changing `harbor-ipc`:

- **Server (`harbor-server`):** Add `scratchpad_search: WorkspaceSearch` on `ServerWorkspace` alongside the main workspace `search: WorkspaceSearch` in [crates/harbor-server/src/workspace/search.rs](../../crates/harbor-server/src/workspace/search.rs). Route `search_query` to `scratchpad_search` when `session_id == self.topology.scratchpad_session` (forcing `SearchScopeDto::CurrentPane`), and extend `has_pending_search`, `advance_search`, `take_dirty_search_update`, and `prune_search_session` to service both slots. When stepping scratchpad matches, `focus_session` already returns `false` for the scratchpad session ([crates/harbor-server/src/workspace/topology.rs](../../crates/harbor-server/src/workspace/topology.rs)), keeping the active main-workspace tab and pane untouched.
- **Client routing (`src/remote_session.rs`, `src/remote_session/commands.rs`):** Maintain a separate `RemoteSearchState` for the scratchpad alongside the main workspace `RemoteSearchState`. Route `ServerMessage::SearchMatches` to the scratchpad state when `session_id` matches `panes.scratchpad_session_id()`, and route `dispatch_search_command` to the scratchpad search controller whenever `workspace_ui.scratchpad().is_expanded()`. Send a cancellation `SearchQuery` (`query: None`) for the scratchpad session when minimizing, closing, promoting, or resetting while expanded.
- **App controller (`crates/harbor-app/src/scratchpad.rs`):** Hold optional scratchpad search UI state (`TextEditingController`, `case_sensitive`, `regex`, `status`, and a dedicated `FocusHandle`) directly on `ScratchpadController`, independent of `PopupSlot`. Clear it automatically inside `minimize` and on session close/loss.
- **UI overlay (`crates/harbor-app-ui/src/scratchpad.rs`, `crates/harbor-app-ui/src/search_bar.rs`):** Reuse search bar styling helpers while rendering the scratchpad search bar inside `floating_window` (above `scratchpad-window-click-guard`) at `Alignment2D::TOP_RIGHT` inside the terminal body area, omitting the scope cycle button and clamping bar width to fit the available floating window width down to `SCRATCHPAD_MIN_WIDTH`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Server dual search routing | `harbor` client → `harbor-server` `ServerWorkspace` | Existing `ClientMessage::SearchQuery { session_id, query, options, scope, step }` (unchanged IPC protocol) | Independent `scratchpad_search` slot routed by `session_id == scratchpad_session` with forced `CurrentPane` scope; active main-workspace tab/pane never changes; `prune_search_session` / close / promote cancels only the affected slot |
| Client search response dispatch | `harbor-server` → [src/remote_session.rs](../../src/remote_session.rs) | `ServerMessage::SearchMatches { session_id, status, active_session_id, active_index, total, session_spans }` | Routes updates and highlight spans to scratchpad `RemoteSearchState` when `session_id == panes.scratchpad_session_id()`, leaving main workspace `RemoteSearchState` and highlights untouched |
| Scratchpad search state & lifecycle | [src/remote_session/commands.rs](../../src/remote_session/commands.rs) → [crates/harbor-app/src/scratchpad.rs](../../crates/harbor-app/src/scratchpad.rs) | `AppCommand::Search*` dispatched while scratchpad is expanded, plus `MinimizeScratchpad` / `CloseScratchpad` / `PromoteScratchpadToTab` / `ResetTerminal` | Independent scratchpad query/options/status state and dedicated `FocusHandle` outside `PopupSlot`; returns focus to `scratchpad.focus_handle()` on close; clears state and cancels server search on minimize/close/promote/reset/exit |
| Scratchpad overlay & input containment | `harbor-app::ScratchpadController` → [crates/harbor-app-ui/src/scratchpad.rs](../../crates/harbor-app-ui/src/scratchpad.rs) | Scratchpad search state, `FocusHandle`, and current `ScratchpadRect` width | Top-right floating glass search bar inside `floating_window` without scope button, clamped to fit down to `SCRATCHPAD_MIN_WIDTH` (`320.0` dp); pointer events stay inside `scratchpad-window-click-guard` and never hit `ModalBarrier` |

## End-to-End Tests

### `SearchOpen` (`Ctrl+Shift+F` / Find) opens scratchpad search when expanded and isolates `SearchOpen`-gated shortcuts
- **Given:** Main workspace has a live pane (optionally with its own search open in `PopupSlot`) and the floating scratchpad is expanded with focus on its PTY.
- **When:** The user presses `Ctrl+Shift+F` (or invokes `Find` from the Command Palette); then closes scratchpad search and presses `F3` / `Esc`.
- **Then:** `SearchOpen` opens the scratchpad search bar inside the floating window and focuses it targeting the scratchpad session. Once scratchpad search is closed (even if main workspace search remains open in `PopupSlot`), `F3` and `Esc` pass through to the scratchpad PTY instead of dispatching against the hidden main workspace search.

### Literal, case-insensitive, regex search and match navigation inside scratchpad viewport
- **Given:** The scratchpad scrollback contains mixed-case text and regex-matchable lines across multiple lines above the viewport.
- **When:** The user searches literally, toggles `CaseSensitive` off, toggles `Regex` on, and navigates with `Enter` / `Shift+Enter`, `F3` / `Shift+F3`, and the Next/Prev buttons.
- **Then:** Status transitions accurately (`Searching…` / `N / M` / `No Result` / error labels for invalid regex, oversized regex, or >128 UTF-8 byte queries), match spans highlight in the scratchpad terminal viewport, navigation scrolls the scratchpad viewport to each match, and the main workspace active tab/pane does not change.

### Main workspace search state remains undisturbed while searching in scratchpad
- **Given:** The main workspace search bar is open in `PopupSlot` with an active query, options, scope (`CurrentTab` or `AllTabs`), match count, and highlight spans.
- **When:** The user expands the scratchpad, presses `Ctrl+F`, runs a different query, toggles options, navigates matches, and closes scratchpad search.
- **Then:** Main workspace search query, options, scope, status/count, active match index, highlight spans, and `PopupSlot` state remain completely unchanged.

### Interacting with scratchpad search bar does not collapse floating scratchpad; closing returns focus to scratchpad PTY
- **Given:** The scratchpad is expanded and its search bar is open.
- **When:** The user clicks the search input, types text, toggles `CaseSensitive` and `Regex`, clicks Prev/Next, and then closes search via `Esc` or the Close button.
- **Then:** None of those interactions trigger `ModalBarrier` dismissal or minimize the scratchpad. After closing search, scratchpad highlights clear and keyboard focus returns directly to `scratchpad.focus_handle()`.

### Minimizing, closing, or promoting scratchpad closes scratchpad search and clears highlights
- **Given:** The scratchpad is expanded with an active search query and highlighted matches.
- **When:** The user minimizes the scratchpad (via outside click, `Ctrl+Shift+J`, or Minimize button), or closes/promotes/exits it.
- **Then:** Scratchpad search closes, the server-side scratchpad search is canceled, and scratchpad highlights are cleared. Re-expanding after minimize starts with no open search bar and no stale query or highlights.

### Narrow scratchpad width keeps top-right search bar within bounds without scope button
- **Given:** The floating scratchpad is resized down to its minimum width (`SCRATCHPAD_MIN_WIDTH = 320.0` dp).
- **When:** The user opens scratchpad search with `Ctrl+F`.
- **Then:** The search bar renders anchored top-right inside the scratchpad terminal area with the multi-pane scope button hidden, clamped to fit within the available width minus insets without overflowing or clipping outside the floating window.

## Decisions

- **Choice:** Anchor the scratchpad search bar as a floating overlay at the top-right inside the scratchpad terminal area with adaptive width (down to `320.0` dp) and omit/hide the scope cycle button.
  - **Reason/source:** Confirmed by user (2026-12-25, A1); mirrors main workspace search bar glass styling ([ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md)) while keeping a single-session scratchpad free of multi-pane scope chrome.
- **Choice:** Minimizing the scratchpad automatically closes scratchpad search, cancels server-side scratchpad search, and clears highlights so re-expanding starts clean.
  - **Reason/source:** Confirmed by user (2026-12-25, A2).
- **Choice:** Keep scratchpad search independent of `PopupSlot` and `ServerWorkspace::search`, reusing existing `ClientMessage::SearchQuery` / `ServerMessage::SearchMatches` keyed by `SessionIdDto` with no `harbor-ipc` `PROTOCOL_VERSION` bump.
  - **Reason/source:** Issue #363 requirement (no disturbance to main workspace search or collapse behavior); existing IPC messages in [crates/harbor-ipc/src/protocol/session.rs](../../crates/harbor-ipc/src/protocol/session.rs) already carry `session_id`; preserves `PopupSlot` single-slot exclusivity ([ADR 0077](../adr/0077-extensible-exclusive-application-popups.md)).
- **Choice:** *(explicit assumption)* `ResetTerminal` invoked while the scratchpad is expanded also closes scratchpad search, cancels the server-side scratchpad search, and clears scratchpad highlights without touching main workspace search.
  - **Reason/source:** Mirrors existing `ResetTerminal` search-cleanup behavior for regular panes in [crates/harbor-app](../../crates/harbor-app) and [src/remote_session/commands.rs](../../src/remote_session/commands.rs#L314-L326).
- **Choice:** *(explicit assumption)* Invoking `Find` from the Command Palette while the scratchpad is expanded closes the palette and opens scratchpad search.
  - **Reason/source:** Consistent with [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md) and [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md) (Command Palette renders in `PopupSlot` above the scratchpad without collapsing it).
- **Choice:** *(explicit assumption)* When the floating window is narrower than the main workspace search bar (`512.0` dp), cap the scratchpad search bar width to the available terminal area minus insets (and allow a tighter inner status slot or compact padding as needed) so all controls remain reachable down to `SCRATCHPAD_MIN_WIDTH = 320.0` dp.
  - **Reason/source:** Consequence of A1 paired with `SCRATCHPAD_MIN_WIDTH = 320.0` dp in [crates/harbor-app/src/scratchpad.rs](../../crates/harbor-app/src/scratchpad.rs).

## Out of Scope

- Multi-pane or cross-tab search (`CurrentTab` / `AllTabs` scope cycling) from within the scratchpad.
- Persisting scratchpad search queries or match state across minimize/re-expand cycles or cold restarts.
- Modifying `harbor-ipc` `PROTOCOL_VERSION`.
- Updating [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md) or [.grimoire/CONTEXT.md](../CONTEXT.md) (deferred as Pending durable knowledge update per user selection, A3).
