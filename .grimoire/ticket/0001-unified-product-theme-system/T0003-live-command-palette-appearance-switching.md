# Live Command Palette Appearance Switching

**Ticket ID:** T0003
**Source:** [Spec 0061](../../spec/0061-unified-product-theme-and-live-appearance-switching.md) (R2, R4, R5; E3, E4, E5, E8), [Spec 0030](../../spec/0030-command-palette.md), [ADR 0069](../../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)
**Status:** Todo

## Goal

Add live appearance-switching `AppCommand` actions to the Command Palette catalog with non-persisting session override semantics in `WorkspaceUiController` so users can switch appearance presets and accessibility modes live without mutating `config.toml`.

## Affected Surfaces

- `crates/harbor-app/src/command.rs` (new palette-visible `AppCommand` variants for appearance presets/fallbacks and optional reset-to-config, plus command IDs/keybinding metadata)
- `crates/harbor-app/src/workspace.rs` & `crates/harbor-app/src/workspace/palette.rs` (`WorkspaceUiController` session override state, immediate live update on command execution, clearing session override on incoming `ConfigUpdateDto` reload, and palette catalog availability/focus routing)
- `crates/harbor-app-ui/src/palette.rs` & `crates/harbor-app-ui/src/workspace/tests/palette_commands.rs` (display/execute appearance commands and verify focus return & no PTY leakage)

## Approach

- Register palette-visible `AppCommand`s for switching application appearance (`dark`, `light`, `system`, `high-contrast`, and reduced-transparency / follow-config toggles as bounded commands) using the existing command registry so [ADR 0069](../../adr/0069-command-palette-source-aware-availability-and-focus.md) availability, filtering, and destination focus rules apply uniformly.
- Store the Command Palette override in `WorkspaceUiController` as an in-memory session override layered over the latest `ConfigUpdateDto` appearance baseline.
- Never write `config.toml` from Command Palette execution; when a `ConfigUpdateDto` reload arrives from `harbor-server`, clear the runtime override so the persisted TOML file becomes authoritative again ([ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).

## Dependencies and Coordination

- **Blocked by:** T0001 (`ConfigUpdateDto` appearance baseline), T0002 (unified appearance tokens/theme model).
- **Blocks:** T0005.
- **Coordination risks:** Coordinates with T0004 on `WorkspaceUiController` state fields; keep session-override storage cleanly separated from OS-signal state.

## Acceptance

- [ ] Appearance-switching commands appear in the Command Palette, filter by query, execute via mouse/keyboard without PTY leakage, and restore focus per [ADR 0069](../../adr/0069-command-palette-source-aware-availability-and-focus.md).
- [ ] Executing a Command Palette appearance switch updates all chrome/overlays immediately without modifying `config.toml` on disk.
- [ ] Subsequent TOML config reload clears the runtime override and restores the `config.toml` baseline.
- [ ] Mounted palette and workspace tests cover switching, no-disk-write invariant, and reload reset.

## Out of Scope

- Writing `config.toml` from the Command Palette ([ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).
- Terminal color-scheme switching commands ([ADR 0058](../../adr/0058-terminal-themes-separate-from-application-appearance.md)).
