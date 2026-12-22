# Compact Hover-Expand Flyout and Host Dwell Timer

**Ticket ID:** T0002
**Source:** [Spec 0071](../../spec/0071-enhanced-tab-rail-interaction.md), GitHub Issue [#295](https://github.com/wangjq4214/harbor/issues/295)
**Status:** Todo

## Goal

Add a deterministic `150ms` hover dwell/debounce controller wired into Harbor's host deadline loop (`src/shell.rs::about_to_wait`, per [ADR 0088](../../adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md)), and render a zero-reflow `Portal` hover-expand flyout when the tab rail is docked in `Compact` mode (whether narrow-clamped or manually selected).

## Affected Surfaces

- `crates/harbor-app/src/tab_view.rs` (or adjacent module re-exported by `harbor-app`) — `RailHoverController` managing trigger/overlay pointer occupancy, `150ms` open/close deadlines, active-drag / group-menu hold locks, and immediate dismiss triggers.
- `crates/harbor-app/src/workspace.rs` — `WorkspaceUiController::advance_rail_hover(now: Instant) -> (bool, Option<Instant>)` (matching `advance_tab_drag` and `advance_notifications`).
- `src/shell.rs` — wire `advance_rail_hover(now)` into `about_to_wait` via `arbitrate_timed_work`.
- `crates/harbor-app-ui/src/tab_rail.rs` and `crates/harbor-app-ui/src/workspace.rs` — wrap compact docked rail trigger and flyout overlay with `MouseRegion`, render expanded rail content inside a `Portal` via `harbor_widget::view!` and shared `GlassAppearance` ([ADR 0070](../../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md)), and degrade to opaque solid surfaces when `opaque_surfaces()` is true ([ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0129](../../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)).
- Unit & UI tests in `crates/harbor-app` and `crates/harbor-app-ui`.

## Approach

- Model hover state deterministically with `Instant` arguments so tests can advance exact millisecond boundaries without sleeping or polling threads.
- Moving the pointer from the compact trigger into the flyout (or back) cancels any pending close deadline.
- Query `TabDragController` (and open group context menu state) to keep the flyout pinned open during active drag or context-menu interaction.
- Immediately dismiss the flyout (zero delay) on `Escape` and whenever an exclusive popup opens ([ADR 0077](../../adr/0077-extensible-exclusive-application-popups.md)).
- Factor the transient glass panel helper so `T0003` can reuse the exact same `GlassAppearance` + `opaque_surfaces()` contract for the `Hidden` floating button and popover.
- Never apply `BackdropFilter` to the persistent docked rail itself ([ADR 0129](../../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)).

## Dependencies and Coordination

- **Blocked by:** `T0001` (requires three-state `RailPresentation` and `Compact` clamping semantics).
- **Blocks:** `T0003` (reuses `RailHoverController`, `src/shell.rs` deadline arbitration, and shared flyout/popover glass helper).
- **Coordination risks:** Shared files (`tab_view.rs`, `tab_rail.rs`, `workspace.rs`).

## Acceptance

- [ ] Hovering the docked `Compact` rail for `< 150ms` and leaving does not open the flyout; remaining hovered for `150ms` opens the expanded flyout via `Portal`.
- [ ] While the flyout is open, full tab titles, groups, and actions are accessible and the terminal viewport width does **not** shrink or reflow.
- [ ] Moving between trigger and flyout cancels pending close; exiting both closes after `150ms`.
- [ ] Active tab drag or open group context menu keeps the flyout open even if pointer leaves; `Escape` or opening an exclusive popup dismisses it immediately.
- [ ] `WorkspaceUiController::advance_rail_hover` is arbitrated in `src/shell.rs::about_to_wait` with zero polling threads.
- [ ] In `reduced_transparency` / `HighContrast` (`opaque_surfaces()`), the flyout renders opaque solid surfaces with `0` `BackdropFilter` nodes.
- [ ] Unit tests cover timer boundaries, handoff, holds, and immediate dismiss; UI tests verify zero terminal reflow and overlay visibility.

## Out of Scope

- Collapsed `Hidden` floating button, attention indicator, and `Hidden` hover popover (`T0003`).
- Applying `BackdropFilter` to persistent docked rail chrome.
