# Floating Scratchpad Portal UI, Drag/Resize, and Bottom-Right Ghost Pill

**Ticket ID:** T0003
**Source:** [Issue #296](https://github.com/wangjq4214/harbor/issues/296), [Spec 0080](../../spec/0080-floating-scratchpad-terminal.md)
**Status:** Todo

## Goal

Render the `Native Glass Material` floating scratchpad `Portal` overlay (below `PopupSlot` modals), drag/resize handles, outside-click collapse, and the bottom-right minimized corner pill reusing `Hidden` Tab Rail's ghost-glass fade logic.

## Affected Surfaces

- `crates/harbor-app-ui/src/workspace.rs` — mount the scratchpad `Portal` above workspace/tab rail and below `PopupSlot` overlays; wire outside-click collapse on direct underlying workspace/tab rail clicks without collapsing when interacting with `PopupSlot` modals.
- `crates/harbor-app-ui/src/` (new scratchpad UI module or integrated helper) — compose the floating window and bottom-right corner pill with `harbor_widget::view!`, compact top drag bar (title, Minimize, Promote to Tab, Close buttons), edge/corner resize handles, and `ExternalSurface`-backed `TerminalWidgetBridge`.
- `crates/harbor-app-ui/src/appearance.rs` — reuse `GlassAppearance::hidden_rail_button_for(appearance, ghost_progress)` and `GlassAppearance::for_appearance` for consistent liquid-glass and opaque/high-contrast styling.
- `crates/harbor-app-ui/src/workspace/tests/` — add UI integration and `dx12-warp` GPU render tests.

## Approach

- Follow [ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md) (`harbor_widget::view!`), [ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md) (`ResolvedAppearance` / `opaque_surfaces` / `HighContrast`), and [ADR 0130](../../adr/0130-widget-runtime-driven-animation-api.md) (`Widget Animation` honoring `Theme.reduced_motion`).
- Position the floating window using the controller's clamped bounds (centered / lower-center by default) with pointer drag on the compact header bar and 8-way edge/corner resize cursors following `Desktop Pointer Cursor Policy`.
- Mount the minimized corner pill at `Alignment2D::new(PositionAlignment::End, PositionAlignment::End)` with `8dp` insets **only when a live scratchpad is minimized**, so it stays diagonally opposite the top-left `Hidden` Tab Rail button (`Start, Start`, `8dp`) and never collides with its expanded popover.
- Drive the corner pill's idle-ghost visual using `GlassAppearance::hidden_rail_button_for(appearance, ghost_progress)` and `220ms EaseInOut` (`RAIL_GHOST_TRANSITION`), matching `crates/harbor-app-ui/src/tab_rail/overlays.rs`.

## Dependencies and Coordination

- **Blocked by:** [T0002](./T0002-scratchpad-controller-commands-and-routing.md) (consumes controller state, clamped rect, idle-ghost state, commands, and `TerminalWidgetBridge`).
- **Blocks:** None.
- **Coordination risks:** `crates/harbor-app-ui/src/workspace.rs` handles `PopupSlot` and `tab_rail` layout; preserve `PopupSlot` stacking above the scratchpad `Portal` and keep tab-rail focus/drag behaviors intact.

## Acceptance

- [ ] Expanded scratchpad renders via `Portal` with `Native Glass Material` above the workspace/tab rail and below `PopupSlot` modals (Command Palette / Confirmation Overlay open above it without collapsing it).
- [ ] Compact top bar drags the window, edge/corner handles resize it within main window bounds, and header Minimize / Promote to Tab / Close buttons invoke their respective actions.
- [ ] Clicking directly on the underlying workspace or tab rail outside the expanded scratchpad collapses it to the bottom-right corner pill while keeping the PTY alive; clicking the pill restores and focuses it.
- [ ] Bottom-right (`End, End`, `8dp`) corner pill appears only when alive and minimized, coexists cleanly with top-left `Hidden` Tab Rail button and popover, fades via `GlassAppearance::hidden_rail_button_for` (`220ms EaseInOut`) after `2500ms` idle, wakes on hover/attention, and honors `reduced_motion`, opaque, and high-contrast modes.
- [ ] UI integration and `dx12-warp` GPU tests cover toggle, drag/resize clamping, outside-click collapse, `PopupSlot` layering, corner pill ghost fade, promote-to-tab, and close; `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes.

## Out of Scope

- Server/IPC session logic (`T0001`) and keybinding/command/bridge plumbing (`T0002`).
- Docking the minimized scratchpad inside the Tab Rail footer.
