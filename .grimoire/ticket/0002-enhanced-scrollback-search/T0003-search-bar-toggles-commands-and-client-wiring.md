# Search Bar Toggles, Commands, and Client Wiring

**Ticket ID:** T0003
**Source:** [Spec 0069](../../spec/0069-enhanced-scrollback-search.md), GitHub Issue #251
**Status:** Done

## Goal

Wire IPC v13 multi-pane/tab search end-to-end into `harbor-app`, `harbor-app-ui`, `harbor-widget`, and `src/remote_session`: render all search-bar buttons as icon-only `IconButton`s (`.selected(bool)` for toggles) wrapped in `harbor_widget::Tooltip` hover tips using `harbor_widget::view!`, extend `LucideIcon` with bundled vector icons for case-sensitive/regex/scope controls, register unbound-by-default toggle/cycle `AppCommand`s, keep the search popup open during programmatic cross-pane/tab navigation, project highlights onto all visible matching panes, show inline error/partial/busy status, and keep `TabManager`'s local search path in parity for headless tests.

## Affected Surfaces

- `crates/harbor-app/src/command.rs` — add `SearchToggleCaseSensitive`, `SearchToggleRegex`, `SearchCycleScope` (unbound globally by default, integrated with palette/command registry as appropriate).
- `crates/harbor-app/src/workspace.rs` — extend `SearchUiState` with `case_sensitive`, `regex`, `scope` (resetting to defaults when opened from closed state) and UI controller helpers.
- `crates/harbor-app/src/search.rs` (+ `tests.rs`) — keep local `TabManager` search in parity with `SearchOptions`, 3-way `SearchScope`, error/partial status formatting, and cross-pane/tab navigation tests.
- `crates/harbor-widget/src/icon.rs` (and its icon shader/rendering path) — add bundled `LucideIcon` vector variants for case-sensitive, regex, and scope controls.
- `crates/harbor-app-ui/src/search_bar.rs` — render all search-bar buttons (case-insensitive, regex, 3-way scope cycle, previous/next/close) as icon-only `IconButton`s (`.selected(bool)` for active toggle states) wrapped in `harbor_widget::Tooltip` hover tips using `harbor_widget::view!` ([ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md)) and existing glass/icon-button styling ([ADR 0070](../../adr/0070-shared-application-glass-presets-with-local-overrides.md)); widen panel modestly as needed while preserving exclusive `PopupSlot` semantics ([ADR 0077](../../adr/0077-extensible-exclusive-application-popups.md)).
- `src/remote_session/commands.rs` (and message handling in `src/remote_session/`) — send/receive IPC v13 search options, scope, multi-session highlight spans, and status; clear highlights across all affected panes on close/clear; keep search popup open when server switches active pane/tab during search navigation.
- UI/GPU tests under `crates/harbor-app-ui/src/workspace/tests/`.

## Approach

- Follow `harbor_widget::view!` conventions for `search_bar.rs` ([ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md)); wrap every `IconButton` (including existing previous/next/close controls) in `harbor_widget::Tooltip` with descriptive hover tips that reflect current state (e.g., match case, regular expression, and active scope `Current pane` / `Current tab` / `All tabs`), use `.selected(bool)` for active toggle states, preserve a stable reserved status slot (`Invalid regex`, `partial/limited`, `Searching…` after 200ms, `current / total`), and never clear user query input on regex error.
- Project accepted highlight spans onto every visible pane in the active tab that has matches; clear stale pane highlights on scope shrink, query error, or close.
- Ensure programmatic pane/tab focus changes triggered by `SearchNext`/`SearchPrevious` do not dismiss or cancel the active search popup.
- Keep `SearchToggleCaseSensitive`, `SearchToggleRegex`, and `SearchCycleScope` unbound globally by default to avoid terminal key conflicts ([ADR 0040](../../adr/0040-application-command-dispatch-and-keybinding-precedence.md)).

## Dependencies and Coordination

- **Blocked by:** T0002 (consumes IPC v13 protocol and server-driven cooperative multi-pane navigation/status).
- **Blocks:** T0004 (documentation, interactive Windows GUI evidence, and final quality gates require delivered UI and client wiring).
- **Coordination risks:** Touches shared files in `crates/harbor-app/src/command.rs`, `workspace.rs`, and `crates/harbor-app-ui/src/search_bar.rs`; verify existing popup/palette/search GPU tests still pass.

## Acceptance

- [x] Search bar renders all controls (case-insensitive, regex, 3-way scope cycle, previous/next/close) as icon-only `IconButton`s (with `.selected(bool)` for toggle states) wrapped in `harbor_widget::Tooltip` hover tips reflecting state/scope, backed by bundled `LucideIcon` vector artwork and composed via `harbor_widget::view!` without crowding the input or status slot.
- [x] `SearchToggleCaseSensitive`, `SearchToggleRegex`, and `SearchCycleScope` work via UI click and command dispatch (unbound globally by default).
- [x] Invalid/oversized regex displays inline status and clears highlights while keeping query text editable.
- [x] Multi-pane highlights project onto all visible matching panes in the active tab, and programmatic cross-pane/tab navigation keeps the search popup open.
- [x] Headless `TabManager` tests (`harbor-app`) and client wiring tests cover options, scope cycling, status transitions (including 200ms `Searching…` and `partial/limited`), and stale-target rejection.
- [x] Targeted unit tests and GPU tests pass:
  `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`

## Out of Scope

- Documentation updates and interactive Windows GUI verification evidence (handled by T0004).
- Persisting search toggles or history across application restarts.
