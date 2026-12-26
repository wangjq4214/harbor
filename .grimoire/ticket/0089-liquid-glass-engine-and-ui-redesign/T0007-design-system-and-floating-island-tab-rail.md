# Unified Glass Design System, Degradation Wiring, and Floating Liquid Side Island Tab Rail

**Ticket ID:** T0007
**Source:** [Spec 0089](../../spec/0089-liquid-glass-engine-and-ui-redesign.md) (R6.1, R6.3, R7.2, R7.3), [ADR 0070](../../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0147](../../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)
**Status:** Todo

## Goal

Overhaul `harbor-app-ui`'s visual design system (`GlassAppearance` and `design_system.rs`) onto iOS 27 optical recipes with automatic WARP/accessibility zero-pass opaque fallback, and redesign Harbor's Tab Rail (`Expanded`, `Compact` + `CompactFlyout`, `Hidden` + `HiddenPopover`) as a cohesive side-by-side padded floating Squircle liquid-glass side island beside an unobstructed terminal canvas.

## Affected Surfaces

- `crates/harbor-app-ui/src/appearance.rs` & `crates/harbor-app-ui/src/appearance/design_system.rs` (rebalanced Dark/Light optical recipes replacing muddy dark veils, unified Squircle radius ladder, refined spacing/typography/keycap hierarchy, zero TOML shader knobs)
- `crates/harbor-app/src/workspace.rs` / `src/shell.rs` (propagate `wgpu::DeviceType::Cpu` / WARP adapter fact into appearance degradation alongside `reduced_transparency` and `HighContrast`)
- `crates/harbor-app-ui/src/workspace.rs` (side-by-side padded floating-island workspace framing with unobstructed terminal canvas)
- `crates/harbor-app-ui/src/tab_rail.rs`, `tab_rail/items.rs`, `tab_rail/overlays.rs`, `tab_rail/drag.rs` (docked floating liquid side island, `GlassGroup` top action cluster, `ProgressiveBlur` tab scroll edges, glass/lens active-tab capsule, `GlassHighlight` hover feedback, unified `CompactFlyout` and `HiddenPopover`)
- `crates/harbor-app-ui/src/workspace/tests/tabs.rs`, `tab_groups.rs`, `theme_surfaces.rs`

## Approach

- Wire adapter `DeviceType::Cpu` (WARP) detection so software rendering automatically forces opaque solid fallback (`0` glass passes, `0` offscreen backdrop VRAM) alongside `reduced_transparency` and `HighContrast`, without mutating user `config.toml`.
- Rebalance `GlassAppearance` and `ProductTokens` for Dark and Light presets: remove heavy muddy black gradient veils in favor of clean iOS 27 `Regular` / `Clear` / subtle accent-tinted glass recipes, Squircle corner hierarchy, refined vertical rhythm, and crisp text/keycap contrast.
- Refactor docked `Expanded` and `Compact` Tab Rail into a side-by-side padded floating Squircle glass island (keeping `Expanded`/`Compact`/`Hidden` toggle, responsive breakpoints, focus stability, Tab Groups, attention badges, and drag-and-drop semantics intact).
- Upgrade the rail's top action cluster (`New terminal`, `New from profile`, etc.) to a `GlassGroup` / `GlassToolbar` cluster, wrap the scrollable tab/group list in `ProgressiveBlur` (top & bottom bands), and apply `GlassHighlight` + active glass/lens selection capsule across docked, `CompactFlyout`, and `HiddenPopover` surfaces.

## Dependencies and Coordination

- **Blocked by:** T0006 (consumes `GlassSurface`, `GlassButton`, `GlassToolbar`/`GlassGroup`, `ProgressiveBlur`, `GlassHighlight`).
- **Blocks:** T0008, T0010.
- **Coordination risks:** T0008 builds directly on the updated `GlassAppearance` and `design_system.rs` tokens established here; keep public workspace/rail test hooks stable and preserve `Desktop Pointer Cursor Policy` and `Tab Group` persistence/drag semantics.

## Acceptance

- [ ] Visual verification directly in the main Harbor application (`harbor-app`): docked `Expanded` and `Compact` Tab Rail render as padded side-by-side floating Squircle liquid-glass islands beside an unobstructed terminal canvas across Dark, Light, HighContrast, `reduced_transparency`, `reduced_motion`, and WARP fallback; `CompactFlyout` and `HiddenPopover` share the same optical language, `GlassGroup` action cluster, `ProgressiveBlur` scroll edges, and `GlassHighlight`/active-tab capsule.
- [ ] All existing Tab Rail interaction contracts pass: `Expanded` / `Compact` / `Hidden` transitions, keyboard shortcuts, focus preservation across breakpoints, `Tab Group` collapse/expand/reorder, attention indicators, and tab/pane drag-and-drop.
- [ ] Under `reduced_transparency`, `HighContrast`, or `wgpu::DeviceType::Cpu` (WARP), the entire floating-island Tab Rail and chrome degrade to crisp opaque solid surfaces emitting `0` glass primitives and `0` backdrop VRAM; under `reduced_motion`, all rail transitions snap with `0` `Poll` frames.
- [ ] `[appearance]` TOML schema remains unchanged (no raw shader knobs) and terminal `[colors]` remain isolated from chrome appearance.
- [ ] Foreground terminal glyphs and resting Tab Rail labels remain sharp and unwarped across `Dark`, `Light`, and `HighContrast`.
- [ ] Full `harbor-app-ui` tests (confirming not-yet-redesigned overlays still pass without regression after `GlassAppearance` / `design_system.rs` updates), WARP `gpu::` regression (`$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`), and `pwsh -NoProfile -File scripts/dev/check_quick.ps1` pass cleanly.

## Out of Scope

- Multi-pane control islands and floating workspace overlays (`SearchBar`, `CommandPalette`, popups, `Scratchpad`, `Notifications`, `Tooltip`) (T0008).
- Hardware GPU whole-chrome benchmark sign-off (T0010).
