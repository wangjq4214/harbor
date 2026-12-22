# Tab Rail Floating Overlay Non-Linear Transitions

**Ticket ID:** T0002
**Source:** [Spec 0072](../../spec/0072-widget-animation-api-and-tab-rail-transitions.md), [Spec 0071](../../spec/0071-enhanced-tab-rail-interaction.md), [ADR 0130](../../adr/0130-widget-runtime-driven-animation-api.md)
**Status:** Done

## Goal

Wire `harbor-widget`'s declarative animation API into `harbor-app-ui` so the `Compact` hover-expand flyout and `Hidden` hover popover expand and collapse with non-linear layout/clip transitions, zero terminal reflow, delayed unmount on close settle, smooth mid-flight hover reversal, and full `reduced_motion` / `opaque_surfaces()` compliance.

## Affected Surfaces

- `crates/harbor-app-ui/src/tab_rail.rs`
- `crates/harbor-app-ui` tests
- `crates/harbor-app/src/tab_view.rs` (only if minimal state exposure is needed; preserve `RailHoverController`'s `150ms` dwell semantics)

## Approach

Use `harbor-widget`'s animation hook/presence API inside `tab_rail` and `hidden_rail_portal`, keeping composition inside `harbor_widget::view!`, `Portal`, and `GlassAppearance` ([ADR 0070](../../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0129](../../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)). Animate layout dimensions/offsets (`SizedBox` / `Align` / `Insets`) combined with rounded clipping (`ClipBehavior`) rather than offscreen opacity or transform passes.

- For the `Compact` hover-expand flyout, animate non-linearly between `56dp` and `200dp` with clipping inside its `Portal`, keeping terminal viewport width unchanged.
- For the `Hidden` hover popover, animate non-linearly on open and close via layout geometry/offset and rounded clipping inside its `Portal`, keeping it mounted until the close transition settles.
- Keep `150ms` dwell timing, drag/context-menu hold guards, and attention badge behavior intact. Pointer re-entry during a closing animation immediately retargets back to open without waiting for unmount; immediate-dismiss triggers (`Escape`, exclusive popup open, tab activation in `Hidden` popover, Restore/Pin click) remain responsive and never block input.

*(Provisional constants, tunable during implementation/visual review: snappy ease-out cubic-bezier such as `cubic-bezier(0.22, 1.0, 0.36, 1.0)` around `180–220ms`, or critically damped spring with no overshoot.)*

## Dependencies and Coordination

- **Blocked by:** `T0001` — Requires the `harbor-widget` animation primitives, declarative `BuildCx` hook/presence API, and `Runtime::update(now)` scheduling contract.
- **Blocks:** None.
- **Coordination risks:** Preserve `Stack -> MouseRegion -> docked` topology in `tab_rail.rs` so breakpoint crossings and overlay animations never drop focus or remount docked rail fibers.

## Acceptance

- [ ] `Compact` hover-expand flyout animates non-linearly between `56dp` and `200dp` with rounded clipping inside its `Portal`, unmounts cleanly after close settles, and causes zero terminal viewport width change throughout.
- [ ] `Hidden` hover popover animates non-linearly on open and close via layout geometry/offset and rounded clipping inside its `Portal`, keeping mounted until close settles and preserving the floating button's attention badge.
- [ ] Existing `150ms` hover dwell timing and drag/context-menu hold guards continue to work as specified in [Spec 0071](../../spec/0071-enhanced-tab-rail-interaction.md).
- [ ] Pointer re-entry during a closing animation reverses smoothly back to open without jumping or premature unmount; `Escape`, exclusive popup open, popover tab activation, and Restore/Pin click remain responsive and never block input.
- [ ] Under `reduced_motion == true`, both overlays snap immediately to target state with `0` animation frames and no `ControlFlowEffect::Poll`.
- [ ] Under `reduced_transparency` or `HighContrast` (`opaque_surfaces() == true`), both overlays remain opaque and emit `0` `BackdropFilter` nodes throughout active transition frames.
- [ ] `cargo test -p harbor-app-ui`, `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`, and `pwsh -NoProfile -File scripts/dev/check_quick.ps1` pass.

## Out of Scope

- Docked rail width animations (`Expanded 200dp` ↔ `Compact 56dp` ↔ `Hidden 0dp`).
- `Tab Group` `Disclosure` collapse/expand animations.
- Modifying `wgpu` rendering pipelines for offscreen `Opacity` or 2D `Transform` layers.
- Persisting animation settings in `config.toml` or syncing over `harbor-ipc`.
