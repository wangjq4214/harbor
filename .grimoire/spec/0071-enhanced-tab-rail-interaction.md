# Enhanced Tab Rail Interaction: Compact/Hidden Toggles, Hover-Expand, and Floating Glass Popover

**Spec ID:** 0071
**Status:** Draft
**Date:** 2026-12-22
**Sources:** GitHub Issue [#295](https://github.com/wangjq4214/harbor/issues/295) (parent tracker `#275`), [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0064](../adr/0064-widget-and-application-component-ownership.md), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0077](../adr/0077-extensible-exclusive-application-popups.md), [ADR 0088](../adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md), [ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)

## Requirements

- **Three-state rail presentation with window-local memory (`harbor-app`):**
  - Extend `RailPresentation` in `crates/harbor-app/src/tab_view.rs` from two width-derived states (`Expanded` `200dp` / `Compact` `56dp`) to three states supporting `Expanded`, `Compact`, and `Hidden` (zero docked layout width).
  - Keep presentation and preference state strictly window-local and in-memory: do **not** modify `config.toml` schema or `harbor-ipc` protocol version (future persistence is deferred to `#250`).
  - Remember the user's last docked preference (`Expanded` vs `Compact`), initialized from the initial window logical width against `EXPANDED_BREAKPOINT_DP` (`900.0`).
  - **Narrow windows (`logical_width < 900.0`):** disallow docked `Expanded` layout and clamp the visible docked presentation to `Compact`.
  - **Wide windows (`logical_width >= 900.0`):** honor the user's manual docked preference across resizes instead of overriding it back to width-derived defaults.
  - **Restoring from `Hidden`:** clicking the collapsed floating button, using an explicit pin/restore control, or toggling hidden off restores the remembered docked preference (clamped to `Compact` if narrow).
  - **Toggling Compact while `Hidden`:** unhides the rail directly into the toggled docked state (clamped to `Compact` if narrow).
- **Separate user controls, Command Palette entries, and default keybindings:**
  - Expose two distinct actions in rail UI controls, Command Palette, and configurable `[keybindings]` ([ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md)):
    - `app.toggle-tab-rail-compact` — Toggle Expanded / Compact, default `Ctrl+Shift+\`.
    - `app.toggle-tab-rail-hidden` — Toggle Hide Rail (Collapse to Button), default `Ctrl+Shift+B`.
  - Keep command dispatch centralized through `AppCommand` / `AppCommandRequest` and keep tab/focus policy consistent with existing rail actions.
- **Hover-expand flyout on docked `Compact` rail (zero terminal reflow):**
  - When the rail is docked in `Compact` mode (whether clamped by narrow width or selected manually), hovering over the compact rail temporarily expands it as a floating overlay/flyout displaying full tab titles, groups, and actions without reflowing or shrinking the terminal viewport.
  - Drive both open and close transitions with a `150ms` hover dwell/debounce delay using Harbor's existing host deadline arbitration pattern (`about_to_wait` / `ControlFlowEffect::WaitUntil` per [ADR 0088](../adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md)), not a polling thread.
  - Moving the pointer between the trigger region (compact rail) and the flyout overlay cancels any pending close deadline.
  - Keep the overlay open while a tab drag (`TabDragController`) or a group context menu is active.
  - Dismiss the overlay immediately (no `150ms` delay) on `Escape` or when an exclusive popup opens ([ADR 0077](../adr/0077-extensible-exclusive-application-popups.md)).
- **Collapsed floating button, attention indicator, and hover popover in `Hidden` mode:**
  - When the rail is `Hidden`, consume zero docked terminal layout width and render a lightweight floating liquid-glass button in the top-left corner via `Portal`.
  - Surface pending attention state (aggregated from `TabSnapshot.needs_attention` per [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md), covering `OSC 7501` `waiting_input`/`error`, notifications, and `OSC 9;4` `error`/`paused`) as a badge/dot/count on the collapsed floating button.
  - Hovering over the collapsed button opens a liquid-glass floating rail popover after the `150ms` dwell delay for quick tab switching and group access; leaving the combined button+popover region closes it after the `150ms` delay.
  - Keep the popover open while a tab drag or group context menu is active; dismiss it immediately on `Escape`, when an exclusive popup opens ([ADR 0077](../adr/0077-extensible-exclusive-application-popups.md)), or when activating a tab from the popover (leaving the rail `Hidden`).
  - Clicking the top-left floating button (or an explicit pin/restore control inside the popover) restores and pins the docked rail to the remembered docked preference (clamped to `Compact` if narrow).
- **UI composition, liquid glass, and accessibility degradation:**
  - Compose the flyout, floating button, and popover using `harbor_widget::view!`, `Portal`, and shared `GlassAppearance` presets ([ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)).
  - In `reduced_transparency` or `HighContrast` (`opaque_surfaces()`), degrade overlays and the floating button to opaque solid surfaces emitting `0` `BackdropFilter` nodes ([ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)).
  - Limit liquid-glass `BackdropFilter` usage strictly to transient floating overlays/button; keep persistent docked rail chrome using existing DWM/token styling per [ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md).

## Solution

Keep rail presentation state, remembered docked preference, and deterministic hover-dwell state inside `harbor-app` ([ADR 0064](../adr/0064-widget-and-application-component-ownership.md)), extending `TabUiController` / `TabUiState` so narrow-window clamping and manual toggles are pure, unit-testable transitions independent of host windowing or `harbor-ipc`. Wire the `150ms` hover dwell timer into `src/shell.rs::about_to_wait` via `WorkspaceUiController::advance_rail_hover(now)` using the same `arbitrate_timed_work` contract as `advance_tab_drag` and `advance_notifications` ([ADR 0088](../adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md)).

In `harbor-app-ui`, render the docked rail (`Expanded` or `Compact`) inside the main `Row` and mount transient hover flyouts, the top-left collapsed floating button, and the `Hidden`-mode glass popover through `Portal` using `view!` and `GlassAppearance` ([ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)). Reuse existing `tab_rail` row, group, drag, and attention-status building blocks so behavior stays consistent across docked, flyout, and popover surfaces.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Rail presentation state & commands | `crates/harbor-app/src/{tab_view.rs, command.rs, workspace.rs}` → `harbor-app-ui` | Logical window width, `AppCommand` toggle actions (`app.toggle-tab-rail-compact`, `app.toggle-tab-rail-hidden`), current `TabSnapshot` list | Effective `RailPresentation` (`Expanded` / `Compact` / `Hidden`), remembered docked preference, narrow-window clamp (`< 900.0`), and `CommandPalette` / keybinding registry entries |
| Host hover-dwell deadline | `crates/harbor-app` (`RailHoverController` / `WorkspaceUiController::advance_rail_hover`) ↔ `src/shell.rs::about_to_wait` | Pointer enter/leave events on trigger/overlay regions, hold flags (active drag, open group menu), immediate-dismiss triggers (`Escape`, exclusive popup, popover tab activate), current `Instant` | `(changed: bool, next_deadline: Option<Instant>)` for `arbitrate_timed_work` enforcing `150ms` open/close dwell with no polling thread |
| Compact flyout & Hidden floating button/popover | `crates/harbor-app-ui/src/{workspace.rs, tab_rail.rs}` → `harbor-widget` (`Portal`, `MouseRegion`, `view!`) | Effective `RailPresentation`, hover visibility, `TabUiState` (tabs, groups, drag state), `ResolvedAppearance` | Zero-reflow `Compact` flyout overlay, zero-width `Hidden` layout with top-left floating button + `needs_attention` badge/count, and `Hidden` hover popover with click-to-restore |
| Glass & accessibility surface contract | `crates/harbor-app-ui/src/appearance.rs` (`GlassAppearance`) → `tab_rail.rs` overlays | `ResolvedAppearance` (`opaque_surfaces()` for `reduced_transparency` / `HighContrast`) | Liquid-glass `BackdropFilter` only on transient floating surfaces in translucent modes; opaque solid surfaces with `0` `BackdropFilter` nodes when `opaque_surfaces()` is true |

## End-to-End Tests

### Separate Compact and Hidden toggles with default keybindings and Command Palette
- **Given:** A wide window (`>= 900dp`) with the tab rail docked in `Expanded` mode.
- **When:** The user toggles Compact (`Ctrl+Shift+\`, rail control, or Command Palette `app.toggle-tab-rail-compact`), then toggles Hidden (`Ctrl+Shift+B`, rail control, or Command Palette `app.toggle-tab-rail-hidden`), then toggles Hidden off again.
- **Then:** First toggle switches docked width from `200dp` to `56dp` (`Compact`); second hides the docked rail (`0dp` width) and shows the top-left floating button; third restores the rail to `Compact` (the remembered docked preference). Toggling Compact while `Hidden` unhides directly into the toggled docked state (`Expanded` on wide windows, clamped to `Compact` on narrow windows).

### Narrow-window clamping and manual preference stability across resizes
- **Given:** A wide window (`>= 900dp`) where the user manually selected `Compact`.
- **When:** The user resizes slightly within wide bounds (e.g., `1200dp` → `950dp` → `1100dp`), then resizes below `900dp` (`800dp`), then back above `900dp` (`1000dp`).
- **Then:** Minor wide resizes keep the user's manual `Compact` preference without reverting to `Expanded`; narrow width clamps docked layout to `Compact` (and blocks docked `Expanded` even if toggled); returning to wide width honors the remembered docked preference.

### Compact hover-expand flyout with 150ms dwell, zero terminal reflow, and interaction guards
- **Given:** The rail is docked in `Compact` mode (either clamped by narrow width or manually chosen).
- **When:** The pointer enters the compact rail for less than `150ms` and leaves; then enters and stays for `150ms`; then moves into the expanded flyout; then exits both for `150ms`. Also test while dragging a tab or with a group context menu open, and pressing `Escape` or opening Command Palette.
- **Then:** Leaving before `150ms` never opens the flyout; after `150ms`, the flyout opens via `Portal` showing full tab titles/groups/actions without changing terminal viewport width; moving between rail and flyout cancels pending close; active drag or group context menu keeps the flyout open; `Escape` or opening an exclusive popup dismisses the flyout immediately.

### Hidden floating button, attention indicator, 150ms glass popover, and click-to-restore
- **Given:** The rail is `Hidden` and background tabs exist where one or more have `needs_attention == true` (e.g., from `OSC 7501` `waiting_input`/`error` or notification).
- **When:** The user observes the top-left floating button, hovers for `150ms`, clicks a tab inside the popover, hovers again, and finally clicks the floating button (or pin/restore control).
- **Then:** The terminal viewport uses full window width; the floating button displays the pending attention badge/count; after `150ms` hover, a liquid-glass popover opens showing tabs and groups; clicking a tab switches to it and immediately dismisses the popover while keeping the rail `Hidden`; clicking the floating button restores and pins the docked rail to the remembered docked preference (clamped to `Compact` if narrow).

### Reduced transparency and High Contrast degradation
- **Given:** `reduced_transparency` or `HighContrast` is active (`opaque_surfaces() == true`).
- **When:** The compact hover-expand flyout, hidden floating button, or hidden hover popover is mounted and rendered.
- **Then:** Every surface remains legible with opaque solid fills and borders, emitting `0` `BackdropFilter` nodes and `0` backdrop blur passes.

## Decisions

- **Choice:** Keep `RailPresentation` / docked preference window-local in memory with no `config.toml` or `harbor-ipc` changes.
  - **Reason/source:** Confirmed by the user during `grimoire-refine`; keeps Issue `#295` bounded while allowing future persistence in `#250`.
- **Choice:** Bind both new commands by default: `app.toggle-tab-rail-hidden` → `Ctrl+Shift+B`, `app.toggle-tab-rail-compact` → `Ctrl+Shift+\`.
  - **Reason/source:** Confirmed by the user during `grimoire-refine`; follows [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md) centralized command registry and keybinding resolution.
- **Choice:** Use a `150ms` hover dwell/debounce delay for both open and close, driven by `advance_rail_hover(now)` in `src/shell.rs::about_to_wait`.
  - **Reason/source:** Confirmed by the user during `grimoire-refine`; reuses Harbor's host deadline arbitration contract ([ADR 0088](../adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md)) instead of introducing background polling threads.
- **Choice:** Use `Portal`, `view!`, and `GlassAppearance` presets for transient floating overlays/button only, degrading to opaque solid surfaces when `opaque_surfaces()` is true.
  - **Reason/source:** Follows [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), and [ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md).
- **Choice:** Aggregate `TabSnapshot.needs_attention` onto the collapsed floating button.
  - **Reason/source:** Reuses existing server-authoritative attention state defined in [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md).
- **Provisional assumptions (low-risk, reversible):**
  - If the user clicks Toggle Compact on a narrow window (`< 900dp`) while already clamped to `Compact`, the effective docked layout stays `Compact` (no docked `Expanded`); the underlying preference behavior on narrow toggle can be verified with explicit unit tests.
  - The collapsed floating button displays a count badge when pending attention count is `> 0` (or dot/count styled consistently with existing `ProductTokens` accent semantics).
  - Existing default keybinding conflicts for `Ctrl+Shift+B` and `Ctrl+Shift+\` are verified during `T0001` against `build_command_registry()` tests; both appeared unused in initial inspection.

## Test Plan

- **Unit tests (`crates/harbor-app`):**
  - `RailPresentation` state machine: initial width mapping, wide manual preference retention across resizes, narrow clamping below `900dp`, `Hidden` → restore remembered preference (clamped if narrow), toggle-compact while `Hidden`, and command registry / keybinding defaults (`Ctrl+Shift+B`, `Ctrl+Shift+\`).
  - `RailHoverController` dwell timer: `< 150ms` enter/leave cancellation, exact `150ms` open/close boundaries, trigger↔overlay handoff cancelling pending close, drag/context-menu hold locks, and immediate dismiss on `Escape` / exclusive popup / tab activate.
- **UI & workspace tests (`crates/harbor-app-ui`):**
  - Docked width transitions (`200dp` ↔ `56dp` ↔ `0dp`), terminal viewport width invariance during compact hover-expand flyout, rail UI toggle buttons, Command Palette discovery and execution.
  - `Hidden` mode top-left floating button visibility, `needs_attention` aggregation/badge visibility (0 vs 1 vs multiple tabs), popover open/close via hover dwell, tab activation dismissing popover while staying `Hidden`, click-to-restore docking.
  - `reduced_transparency` / `HighContrast` emitting `0` `BackdropFilter` nodes on flyout, floating button, and popover.
- **GPU / visual check:**
  - `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`
- **Quality gate:**
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`

## Out of Scope

- Persisting rail presentation mode to `config.toml` or syncing it over `harbor-ipc` (deferred to `#250`).
- Applying native `BackdropFilter` liquid glass to the persistent docked tab rail, status bar, or pane chrome ([ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)).
- Changing `OSC 7501` / `OSC 9;4` / notification attention semantics ([ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md)).

## Future Evolution

- Workspace layout persistence (`#250`) can serialize the window's docked preference and `Hidden` state once session restoration lands.
