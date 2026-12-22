# Widget Animation API and Tab Rail Floating Overlay Transitions

**Source:** [Spec 0072](../../spec/0072-widget-animation-api-and-tab-rail-transitions.md), [ADR 0130](../../adr/0130-widget-runtime-driven-animation-api.md)
**Ticket folder:** `.grimoire/ticket/0005-widget-animation-api-and-tab-rail-transitions/`

## Overview

Introduce a reusable, runtime-driven declarative animation API in `harbor-widget` (non-linear easing curves, spring physics, mid-flight retargeting, exit-transition presence, `ControlFlowEffect::Poll` ↔ `Wait` scheduling, and automatic `Theme.reduced_motion` snapping) and apply it to the `Compact` hover-expand flyout and `Hidden` hover popover in `harbor-app-ui` using layout geometry/offsets and rounded clipping with zero terminal reflow.

Docked rail width transitions, `Tab Group` collapse/expand animations, `wgpu` offscreen `Opacity` / 2D `Transform` layers, and `config.toml` animation settings are out of scope.

## Delivery Surfaces

- `crates/harbor-widget/src/{animation.rs, lib.rs, view.rs, runtime.rs, signal.rs}` and `harbor-widget` tests
- `crates/harbor-app-ui/src/tab_rail.rs` and `harbor-app-ui` tests

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Tab rail floating overlays consume the `harbor-widget` animation API, presence lifetime, and `Runtime::update(now)` scheduling contract |

## Recommended Order

1. **T0001** — Build and verify the `harbor-widget` animation primitives, declarative `BuildCx` hook/presence API, and `Runtime::update(now)` scheduler integration.
2. **T0002** — Wire the animation API into `harbor-app-ui` for the `Compact` hover-expand flyout and `Hidden` hover popover transitions.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-widget-animation-primitives-and-runtime-scheduler.md](./T0001-widget-animation-primitives-and-runtime-scheduler.md) | Reusable non-linear curve/spring primitives, `BuildCx` transition/presence hook, `Runtime::update(now)` `Poll` ↔ `Wait` scheduling, mid-flight retargeting, and `Theme.reduced_motion` instant snap |
| T0002 | [T0002-tab-rail-floating-overlay-nonlinear-transitions.md](./T0002-tab-rail-floating-overlay-nonlinear-transitions.md) | Clipped non-linear layout transitions for `Compact` flyout and `Hidden` popover with zero terminal reflow, delayed unmount on close settle, hover re-entry reversal, and accessibility compliance |
