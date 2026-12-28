# Unified Glass Design System, Degradation Wiring, and Overlay-Only Tab Rail Polish

**Ticket ID:** T0007
**Source:** [Spec 0089](../../spec/0089-liquid-glass-engine-and-ui-redesign.md) (R6.1, R6.3, R7.2, R7.3), [ADR 0070](../../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0147](../../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)
**Status:** Todo

## Goal

Overhaul `harbor-app-ui`'s visual design system (`GlassAppearance` and `design_system.rs`) onto iOS 27 optical recipes with automatic WARP/accessibility zero-pass opaque fallback, keep the docked Tab Rail (`Expanded` and `Compact`) as clean flat chrome over host Acrylic (`0` in-window glass, `0` `ProgressiveBlur`, `0` backdrop VRAM, no `6 dp` gap, bottom-anchored actions), and unify Harbor's floating rail overlays (`CompactFlyout`, `Hidden` floating button, and `HiddenPopover`) onto the cohesive `Regular` Liquid Glass surface (`GlassSpec::regular(is_dark)`, transparent `panel_fill`, zero `panel_border`, `12 dp` Squircle radius).

## Affected Surfaces

- `crates/harbor-app-ui/src/appearance.rs` & `crates/harbor-app-ui/src/appearance/design_system.rs` (unified Dark/Light optical recipes for floating overlays matching `CompactFlyout`, Squircle radius ladder, refined spacing/typography/keycap hierarchy, zero TOML shader knobs)
- `crates/harbor-app/src/workspace.rs` / `src/shell.rs` (propagate `wgpu::DeviceType::Cpu` / WARP adapter fact into appearance degradation alongside `reduced_transparency` and `HighContrast`)
- `crates/harbor-app-ui/src/tab_rail.rs`, `tab_rail/items.rs`, `tab_rail/overlays.rs`, `tab_rail/drag.rs` (clean flat docked `Expanded`/`Compact` rail with bottom action buttons and `0` glass/blur primitives; unified `GlassAppearance::for_appearance(appearance, false)` glass on `CompactFlyout`, `Hidden` floating button, and `HiddenPopover`)
- `crates/harbor-app-ui/src/workspace/tests.rs`, `workspace/tests/tabs.rs`, `tab_groups.rs`, `theme_surfaces.rs`, `crates/harbor-app-ui/tests/pane_layout.rs`

## Approach

- Wire adapter `DeviceType::Cpu` (WARP) detection so software rendering automatically forces opaque solid fallback (`0` glass passes, `0` offscreen backdrop VRAM) alongside `reduced_transparency` and `HighContrast`, without mutating user `config.toml`.
- Keep `GlassAppearance::for_appearance(appearance, false)` on the clean `CompactFlyout` optical recipe (`GlassSpec::regular(is_dark)`, `Paint::Solid(Color::TRANSPARENT)` fill, zero `panel_border`, `12.0 dp` Squircle radius) and keep `ProductTokens` balanced across Dark, Light, and HighContrast without adding muddy black veils.
- Ensure docked `Expanded` and `Compact` Tab Rail emit `0` `Primitive::Glass`, `0` `Primitive::Backdrop`, `0` `Primitive::ProgressiveBlur`, and `0` backdrop VRAM (no `6 dp` floating-island gap; action cluster remains anchored at the bottom; existing `Expanded`/`Compact`/`Hidden` toggle, responsive breakpoints, focus stability, Tab Groups, attention badges, and drag-and-drop semantics stay intact).
- Unify `CompactFlyout`, `Hidden` floating button, and `HiddenPopover` onto the shared overlay glass recipe while preserving immediate snap under `reduced_motion` and full opaque degradation under `reduced_transparency`, `HighContrast`, and WARP.

## Dependencies and Coordination

- **Blocked by:** T0006 (consumes `GlassSurface` / `BackdropFilter::glass` / `GlassSpec` engine primitives; docked rail uses flat tokens without `GlassGroup` or `ProgressiveBlur`).
- **Blocks:** T0008, T0010.
- **Coordination risks:** T0008 builds directly on the updated `GlassAppearance` and `design_system.rs` tokens established here; keep public workspace/rail test hooks stable and preserve `Desktop Pointer Cursor Policy` and `Tab Group` persistence/drag semantics.

## Acceptance

- [ ] Visual verification directly in the main Harbor application (`harbor-app`): docked `Expanded` and `Compact` Tab Rail render cleanly and flat over host Acrylic (`0` glass/blur primitives, no `6 dp` gap, bottom action buttons); `CompactFlyout`, `Hidden` floating button, and `HiddenPopover` share the unified iOS 27 `Regular` glass recipe (`GlassSpec::regular(is_dark)`, transparent fill, zero border, `12 dp` Squircle) across Dark and Light presets.
- [ ] All existing Tab Rail interaction contracts pass: `Expanded` / `Compact` / `Hidden` transitions, keyboard shortcuts, focus preservation across breakpoints, `Tab Group` collapse/expand/reorder, attention indicators, and tab/pane drag-and-drop.
- [ ] At rest in docked `Expanded` or `Compact` mode (even with Dark/Light translucency enabled), Tab Rail emits `0` `Primitive::Glass`, `0` `Primitive::Backdrop`, `0` `Primitive::ProgressiveBlur`, and `0` offscreen backdrop VRAM.
- [ ] Under `reduced_transparency`, `HighContrast`, or `wgpu::DeviceType::Cpu` (WARP), `CompactFlyout`, `Hidden` button, `HiddenPopover`, and all chrome degrade to crisp opaque solid surfaces emitting `0` glass primitives and `0` backdrop VRAM; under `reduced_motion`, all rail overlay transitions snap with `0` `Poll` frames.
- [ ] `[appearance]` TOML schema remains unchanged (no raw shader knobs) and terminal `[colors]` remain isolated from chrome appearance.
- [ ] Foreground terminal glyphs and resting Tab Rail labels remain sharp and unwarped across `Dark`, `Light`, and `HighContrast`.
- [ ] Full `harbor-app-ui` tests, WARP `gpu::` regression (`$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`), and `pwsh -NoProfile -File scripts/dev/check_quick.ps1` pass cleanly.

## Out of Scope

- Adding in-window `Primitive::Glass` or `ProgressiveBlur` onto persistent docked Tab Rail (`Expanded` / `Compact`).
- Multi-pane control islands and floating workspace overlays (`SearchBar`, `CommandPalette`, popups, `Scratchpad`, `Notifications`, `Tooltip`) (T0008).
- Hardware GPU overlay benchmark sign-off (T0010).
