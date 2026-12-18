# Unified Product Theme Tokens and Chrome/Overlay Surfaces

**Ticket ID:** T0002
**Source:** [Spec 0061](../../spec/0061-unified-product-theme-and-live-appearance-switching.md) (R1, R2, R5, R6; E1, E4, E5, E6, E7, E8), [design-system.md](../../../docs/developer/design-system.md), [ADR 0058](../../adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0070](../../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0111](../../adr/0111-in-window-liquid-glass-confirmation-overlay.md)
**Status:** Todo

## Goal

Establish a unified application design-token system and root `ThemeProvider` across `harbor-widget` and `harbor-app-ui`, supporting `dark`, `light`, `high-contrast`, opaque/reduced-transparency, reduced-motion, and active/inactive window states across all chrome and overlay surfaces without coupling to terminal `[colors]` or weakening confirmation dialog safety.

## Affected Surfaces

- `crates/harbor-widget/src/theme.rs` & `crates/harbor-widget/src/widgets/split_pane.rs` (minimal generic theme tokens/hooks where widgets currently hardcode divider/focus/control values, keeping generic `harbor-widget` defaults flat and Harbor-free per [ADR 0064](../../adr/0064-widget-and-application-component-ownership.md))
- `crates/harbor-app-ui/src/appearance.rs` & `crates/harbor-app-ui/src/appearance/design_system.rs` (unified tokens: spacing, corner radii, borders, focus rings, separators, elevation/surface roles; preset recipes for `dark` Glacier glass, `light` day glass, `high-contrast` opaque, plus `reduced_transparency` opaque degradation, `reduced_motion`, and active/inactive window chrome)
- `crates/harbor-app-ui/src/workspace.rs` (inject root `ThemeProvider` from resolved appearance state; wire active/inactive chrome & `SplitPane` styling)
- `crates/harbor-app-ui/src/tab_rail.rs`, `crates/harbor-app-ui/src/palette.rs`, `crates/harbor-app-ui/src/search_bar.rs`, `crates/harbor-app-ui/src/confirmation.rs` (consume unified tokens/glass-or-opaque surfaces consistently while preserving Quick Save, notifications, and disconnect consistency and `view!` usage per [ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md))

## Approach

- Extend `design_system.rs` and `appearance.rs` from Quick Save/Confirmation-only styling to a product-wide resolved theme builder parameterized by effective appearance mode (`Dark` | `Light` | `HighContrast`), `reduced_transparency`, `reduced_motion`, and `window_active`.
- Ensure `high-contrast` or `reduced_transparency = true` degrades `GlassAppearance` (`GlassPanel`) and `ControlBackdrop` pills/rows to opaque solid fills with high-clarity borders, separators, and visible focus rings, while preserving sharp text and hit testing.
- Ensure `dark` retains the established Glacier dark visual quality and `light` provides legible day-mode glass surfaces and foreground contrast.
- Keep `confirmation.rs` safety contracts unchanged: `FocusScope::modal(true)`, `PopupSlot` exclusivity, safe default Cancel/Deny focus, and legible preview/actions under every preset and fallback ([ADR 0111](../../adr/0111-in-window-liquid-glass-confirmation-overlay.md)).
- Preserve terminal surface neutrality: terminal glyph/background rendering reads only `Palette`, never application chrome tokens ([ADR 0058](../../adr/0058-terminal-themes-separate-from-application-appearance.md)).

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0003, T0004, T0005.
- **Coordination risks:** Shared files with T0003 (`palette.rs`) and T0004 (`workspace.rs`); keep T0002 focused on token/theme consumption and pure UI inputs so T0003/T0004 only wire state and commands.

## Acceptance

- [ ] Root `ThemeProvider` supplies unified tokens to side rail, tabs, pane splitters, command palette, search bar, confirmation overlays, Quick Save, notifications, and disconnect overlay.
- [ ] `dark`, `light`, `high-contrast`, opaque (`reduced_transparency`), `reduced_motion`, and active/inactive window states render cleanly with consistent spacing, radii, borders, separators, and focus rings.
- [ ] Mounted UI tests (`harbor-app-ui`) and offscreen GPU WARP tests (`HARBOR_TEST_GPU=dx12-warp`) verify glass vs. opaque/high-contrast rendering, confirmation overlay safety/readability, and terminal text sharpness across `1.0x`/`1.5x`/`2.0x` DPI.

## Out of Scope

- Mandatory full-scene refraction (N14).
- TOML parsing/IPC transport (T0001), Command Palette commands (T0003), and Win32 OS signal listeners (T0004).
