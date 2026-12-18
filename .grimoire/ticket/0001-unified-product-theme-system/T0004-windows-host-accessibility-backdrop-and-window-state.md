# Windows Host Accessibility, Backdrop Degradation, and Window State

**Ticket ID:** T0004
**Source:** [Spec 0061](../../spec/0061-unified-product-theme-and-live-appearance-switching.md) (R2, R5, R6; E5, E6, E7), [ADR 0026](../../adr/0026-unified-window-backdrop-tint-chain.md), [ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)
**Status:** Todo

## Goal

Observe Windows OS appearance/accessibility preferences, window active/inactive focus, and DPI changes in `harbor.exe`, and coordinate `src/backdrop.rs` with `WorkspaceUiController` so `system` tracking and opaque/high-contrast/reduced-transparency fallbacks apply live across both the compositor backdrop and in-window UI.

## Affected Surfaces

- `src/backdrop.rs`, `src/backdrop/wasdk.rs` (switch window compositor backdrop between acrylic/tint and opaque fallback when effective appearance requires opaque/high-contrast or `reduced_transparency`, plus unit/backend tests)
- `src/event.rs`, `src/window_helpers.rs`, `src/remote_session.rs` (startup queries + live `WM_SETTINGCHANGE` / `WindowEvent::Focused` / `ScaleFactorChanged` handling for Windows light/dark app mode, `SPI_GETHIGHCONTRAST`, system transparency, and `SPI_GETCLIENTAREAANIMATION`)
- `crates/harbor-app/src/workspace.rs` & `crates/harbor-app-ui/src/workspace.rs` (host-injected OS signal snapshot, active/inactive window flag, and effective appearance resolution combining config + session override + OS state)

## Approach

- Encapsulate Win32 system queries behind a small testable struct (system dark/light, high contrast, transparency enabled, reduced motion) queried at window creation and refreshed on `WM_SETTINGCHANGE` (plus `Focused` for active/inactive chrome state).
- Reconcile effective appearance using: Command Palette session override (if any) → configured `[appearance]` TOML → Windows OS signals for any setting left on `system`.
- When effective appearance resolves to `high-contrast` or `reduced_transparency = true`, instruct `src/backdrop.rs` to apply the opaque fallback (and update `backdrop_available` / fallback RGB cleanly) so translucent window acrylic never leaks behind opaque high-contrast chrome.
- Keep `MainWindowRootInputs` / HMR root inputs synchronized so dev HMR reloads preserve effective appearance, active/inactive state, and DPI sharpness.

## Dependencies and Coordination

- **Blocked by:** T0001 (configured `[appearance]` in `ConfigUpdateDto`), T0002 (UI opaque/high-contrast/reduced-motion/active-inactive rendering).
- **Blocks:** T0005.
- **Coordination risks:** Shares `WorkspaceUiController` with T0003; keep OS-signal ingestion in a dedicated state struct/setter on `WorkspaceUiController`.

## Acceptance

- [ ] Startup and live `WM_SETTINGCHANGE` updates reflect Windows light/dark theme, high contrast (`SPI_GETHIGHCONTRAST`), transparency, and reduced motion (`SPI_GETCLIENTAREAANIMATION`) when configured as `system`.
- [ ] Explicit `[appearance]` TOML or Command Palette overrides take precedence over OS flags.
- [ ] Effective `high-contrast` or `reduced_transparency` switches both `src/backdrop.rs` and `harbor-app-ui` glass surfaces to opaque rendering; restoring translucent mode re-enables backdrop when available.
- [ ] Window focus (`Focused(true/false)`) and DPI changes (`1.0x`/`1.5x`/`2.0x`) update active/inactive chrome cleanly without clipping or blurry borders/text.

## Out of Scope

- Mandatory full-scene refraction (N14).
- Persisting runtime overrides to `config.toml` ([ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).
