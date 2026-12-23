# Per-Pane Top-Center Hover Pill and Maximized Indicator UI

**Ticket ID:** T0002
**Source:** [Issue #297](https://github.com/wangjq4214/harbor/issues/297), [Spec 0078](../../spec/0078-pane-maximize-ui-and-drag-rearrangement.md), [ADR 0135](../../adr/0135-pane-maximize-affordances-and-drag-rearrangement.md)
**Status:** Todo

## Goal

Render a multi-pane-only per-pane top-center translucent indicator bar that smoothly expands on hover into a compact liquid-glass action pill (targeted **Maximize / Restore** with resolved shortcut tooltip, **Close**), a persistent maximized status pill (`Maximized (1/N) · Restore`) with one-click restore, and a subtle zoomed badge/icon on the corresponding `tab_rail` item.

## Affected Surfaces

- `crates/harbor-app-ui/src/workspace.rs` — mount the top-center hover pill per pane when `pane_count > 1` (none on single-pane tabs) and the persistent maximized indicator pill when `TabSnapshot.maximized` is true; keep a clean attachment point on the indicator bar for T0003's drag gesture.
- `crates/harbor-app-ui/src/tab_rail/items.rs` (and supporting rail styles) — display a subtle zoomed badge/icon when `TabSnapshot.maximized` is true.
- `crates/harbor-app-ui/src/appearance.rs` — `GlassAppearance` styling for the hover pill and maximized status pill respecting appearance presets and opaque/accessibility fallbacks.
- `crates/harbor-app/src/command.rs` (helper only if needed) — format/lookup the current resolved shortcut chord for `app.maximize-pane` to populate tooltips.

## Approach

- Compose all multi-layer/conditional chrome with `harbor_widget::view!` ([ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md)), matching the existing `broadcast_warning_banner` pattern.
- Use `GlassAppearance` and appearance/accessibility tokens ([ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)) and runtime-driven animation honoring `Theme.reduced_motion` ([ADR 0130](../../adr/0130-widget-runtime-driven-animation-api.md)) for smooth hover expansion.
- Wire **Maximize / Restore** and **Close** buttons to the targeted pane actions from T0001 so clicking an unfocused pane's pill acts on that pane directly.
- Display `Maximized (1/N) · Restore` (or equivalent count) with one-click restore and resolved shortcut tooltip while maximized, without obscuring or clashing with the `Broadcast` warning banner (since broadcast clears on maximize).

## Dependencies and Coordination

- **Blocked by:** T0001 (requires targeted pane Maximize/Close actions and auto-restore semantics).
- **Blocks:** T0003 (drag gesture attaches to the multi-pane top-center translucent indicator bar introduced here).
- **Coordination risks:** Shares `crates/harbor-app-ui/src/workspace.rs` and `tab_rail` files with T0003; keep the resting indicator bar structured cleanly so T0003 can wrap pointer-drag handlers without rewriting pill layout.

## Acceptance

- [ ] Single-pane tabs render no top-center indicator bar and remain unobscured.
- [ ] Multi-pane tabs display a subtle translucent indicator bar at the top-center of each pane at rest; hovering smoothly expands it into a compact liquid-glass pill with **Maximize / Restore** (showing resolved `app.maximize-pane` shortcut tooltip, default `Ctrl+Shift+M`) and **Close** targeting that specific pane.
- [ ] Hover expansion honors `Theme.reduced_motion` and appearance/accessibility fallbacks (dark, light, high-contrast, reduced transparency).
- [ ] While `TabSnapshot.maximized` is true, a persistent lightweight liquid-glass indicator pill with one-click restore and shortcut tooltip is visible, and the tab item in `tab_rail` displays a subtle zoomed badge/icon.
- [ ] No right-click pane context menu is added.
- [ ] UI unit tests, offscreen GPU tests (`$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`), and `scripts/dev/check_quick.ps1` pass.

## Out of Scope

- Drag-to-rearrange, drop-zone preview overlays, and cross-tab detach/merge (T0003).
- Right-click pane context menu.
- Single-pane tab indicator bar.
