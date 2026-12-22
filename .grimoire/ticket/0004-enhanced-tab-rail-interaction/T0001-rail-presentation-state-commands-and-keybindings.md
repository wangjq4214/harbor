# Rail Presentation State, Separate Commands, and Keybindings

**Ticket ID:** T0001
**Source:** [Spec 0071](../../spec/0071-enhanced-tab-rail-interaction.md), GitHub Issue [#295](https://github.com/wangjq4214/harbor/issues/295)
**Status:** Todo

## Goal

Extend `tab_rail` state management in `harbor-app` to support three window-local in-memory states (`Expanded`, `Compact`, `Hidden`) with remembered docked preference and narrow-window clamping (`< 900dp`), and wire two separate toggle actions (`app.toggle-tab-rail-compact` and `app.toggle-tab-rail-hidden`) into the command registry, Command Palette, default keybindings, and rail UI controls.

## Affected Surfaces

- `crates/harbor-app/src/tab_view.rs` — `RailPresentation` (`Expanded` / `Compact` / `Hidden`), remembered docked preference, width clamping (`EXPANDED_BREAKPOINT_DP = 900.0`), and toggle methods on `TabUiController`.
- `crates/harbor-app/src/command.rs` — `AppCommand` variants (or `TabCommand` variants), `build_command_registry()` entries:
  - `app.toggle-tab-rail-compact` (default `Ctrl+Shift+\`, palette visible)
  - `app.toggle-tab-rail-hidden` (default `Ctrl+Shift+B`, palette visible)
- `crates/harbor-app/src/workspace.rs` and command dispatch handlers — handle toggle commands without modifying `config.toml` or `harbor-ipc`.
- `crates/harbor-app-ui/src/tab_rail.rs` and `crates/harbor-app-ui/src/workspace.rs` — render zero-width layout slot when `Hidden` (placeholder until `T0003` mounts the floating button) and add distinct Compact/Hide controls in the rail UI using `harbor_widget::view!` ([ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md)).
- Unit & workspace tests in `crates/harbor-app` and `crates/harbor-app-ui/src/workspace/tests/tabs.rs`.

## Approach

- Track the remembered docked preference (`Expanded` vs `Compact`) alongside effective `RailPresentation` and last known logical width inside `TabUiState` / `TabUiController` so `update_presentation(logical_width)` and `sync_with_layout_and_groups(...)` never override a manual wide-window choice.
- Clamp docked presentation to `Compact` whenever `logical_width < EXPANDED_BREAKPOINT_DP` (or non-finite).
- Ensure restoring from `Hidden` returns the remembered docked preference (clamped to `Compact` if narrow), and invoking toggle-compact while `Hidden` unhides directly into the toggled docked state (clamped to `Compact` if narrow).
- Keep the existing `Ctrl+Shift+B` / `Ctrl+Shift+\` registry free of conflicts (verify via existing command registry tests).
- Update any existing tests in `crates/harbor-app-ui/src/workspace/tests/tabs.rs` that assumed purely width-driven switching across `900dp`.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** `T0002` (needs 3-state presentation and toggle semantics), `T0003` (needs `Hidden` state, restore semantics, and toggle-hidden command).
- **Coordination risks:** Shared files (`tab_view.rs`, `tab_rail.rs`, `workspace.rs`); run before `T0002` and `T0003`.

## Acceptance

- [ ] `RailPresentation` supports `Expanded` (`200dp`), `Compact` (`56dp`), and `Hidden` (`0dp` docked width) in window-local memory with zero `config.toml` or `harbor-ipc` changes.
- [ ] On wide windows (`>= 900dp`), manual `Compact` or `Expanded` choice persists across resizes until changed by the user; below `900dp`, docked presentation is clamped to `Compact`.
- [ ] `app.toggle-tab-rail-compact` (`Ctrl+Shift+\`) and `app.toggle-tab-rail-hidden` (`Ctrl+Shift+B`) are registered in the command registry, discoverable in Command Palette, configurable via `[keybindings]`, and exposed as distinct controls in the tab rail.
- [ ] Restoring from `Hidden` restores the remembered docked preference (clamped to `Compact` if narrow); toggling compact while `Hidden` unhides into the toggled docked state (clamped if narrow).
- [ ] Unit and UI/workspace tests cover all state transitions, resize clamping, default keybindings, Command Palette execution, and zero-width `Hidden` docked layout.

## Out of Scope

- Hover-expand flyout overlay and `150ms` dwell timer (`T0002`).
- Collapsed floating button, attention indicator, and liquid-glass popover (`T0003`).
- Persisting rail state to `config.toml` or `harbor-ipc` (deferred to `#250`).
