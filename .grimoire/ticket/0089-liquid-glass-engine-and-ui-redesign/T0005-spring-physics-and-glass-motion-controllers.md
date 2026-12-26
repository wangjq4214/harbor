# Spring Physics Extensions and Glass Motion Controllers (`Flex`, `Drift`, `Lens`, `Morph`)

**Ticket ID:** T0005
**Source:** [Spec 0089](../../spec/0089-liquid-glass-engine-and-ui-redesign.md) (R4.3), [ADR 0130](../../adr/0130-widget-runtime-driven-animation-api.md), [ADR 0146](../../adr/0146-full-native-liquid-glass-engine-and-compositing.md)
**Status:** Todo

## Goal

Extend `harbor-widget`'s spring physics with iOS `(response, damping_ratio)` timing, impulse velocity preservation, and rubber-band damping, and implement `Runtime::update(now)`-driven `Flex`, `Drift`, `Lens`, and `Morph` motion controllers with desktop mouse attenuation and `Theme.reduced_motion` immediate snapping.

## Affected Surfaces

- `crates/harbor-widget/src/animation.rs` (`SpringSpec::from_response_damping`, impulse support, `soft`/`band` rubber-band helpers)
- `crates/harbor-widget/src/glass/motion/flex.rs` (new: `Flex` press growth, drag lean/stretch, pointer `Glow` synthesis, 50% desktop mouse attenuation, `Drift` velocity squash/stretch)
- `crates/harbor-widget/src/glass/motion/lens.rs` (new: `Lens` rest ↔ lifted recipe/size/radius interpolation + `Drift`)
- `crates/harbor-widget/src/glass/motion/morph.rs` (new: `Morph` two-shape SDF liquid menu open/close + softened content cut geometry)
- `crates/harbor-widget/src/glass/motion/mod.rs`
- `crates/harbor-widget/examples/glass_gallery.rs` (add interactive `Flex`/`Drift`/`Lens`/`Morph` motion playground section)

## Approach

- Port exact closed-form iOS spring conversion (`stiffness = (2π / response)^2`, `damping = 4π * damping_ratio / response`) and impulse injection into `SpringSpec` / `AnimationTrack` while preserving `Runtime::update(now)`'s `Poll` → `Wait` lifecycle ([ADR 0130](../../adr/0130-widget-runtime-driven-animation-api.md)).
- Implement `Flex` (driving `VisualTransform` + `Glow`) and `Drift` (driving velocity-coupled scale distortion on moving lenses) with pointer-type awareness (desktop mouse receives `0.5x` give by default).
- Implement `Lens` interpolating between lowered/rest recipes (`lowered` in upstream `recipe.ts`) and lifted `Lens`/`Knob`/`Thumb` recipes while managing `uContent` activation.
- Implement `Morph` driving two-shape `GlassGroup` geometry (`trigger` + `menu` shapes, `soft` Clark parameter, and menu clip cut) so menus flow smoothly out of buttons/toolbars and collapse back without sudden pops.
- Honor `Theme.reduced_motion` uniformly across all four controllers: snap directly to target state with `0` intermediate `Poll` frames.

## Dependencies and Coordination

- **Blocked by:** T0002 (`Morph` drives multi-shape SDF `soft`/`melt`), T0004 (`Flex`/`Drift`/`Lens` drive `VisualTransform` and `uContent`).
- **Blocks:** T0006.
- **Coordination risks:** Ensure motion state integrates cleanly with `Runtime` fiber hooks so mid-flight retargeting (e.g. interrupting a closing menu or reversing a drag) never leaks active `Poll` subscriptions.

## Acceptance

- [ ] Unit tests verify `SpringSpec::from_response_damping`, impulse velocity preservation, rubber-band `soft`/`band` monotonicity, and exact settlement to `ControlFlowEffect::Wait`.
- [ ] Unit tests verify `Flex` produces bounded growth/lean/glow under press+drag (with 50% mouse attenuation), `Drift` stretches along velocity and squashes on braking, `Lens` interpolates rest ↔ lifted recipes cleanly, and `Morph` transitions smoothly between trigger and panel bounds (including mid-flight reversal).
- [ ] Under `Theme.reduced_motion == true`, all four controllers snap immediately to target geometry/recipe with `0` `Poll` frames.
- [ ] `cargo run -p harbor-widget --features winit --example glass_gallery` interactively verifies clicking/dragging demonstrates `Flex` press growth/lean/glow, `Drift` velocity squash/stretch, `Lens` rest↔lifted transition, and `Morph` menu open/close (including mid-flight reversal and immediate snap under `reduced_motion`).

## Out of Scope

- Wiring individual widgets (`GlassButton`, `GlassMenu`, `GlassSegmentedControl`, etc.) (T0006).
