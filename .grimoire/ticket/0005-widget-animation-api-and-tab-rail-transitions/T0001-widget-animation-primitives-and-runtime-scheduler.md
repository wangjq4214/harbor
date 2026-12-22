# Widget Animation Primitives and Runtime Scheduler Integration

**Ticket ID:** T0001
**Source:** [Spec 0072](../../spec/0072-widget-animation-api-and-tab-rail-transitions.md), [ADR 0130](../../adr/0130-widget-runtime-driven-animation-api.md)
**Status:** Todo

## Goal

Add reusable, platform-neutral non-linear easing curves and spring physics primitives, a declarative `BuildCx` transition/presence API, `Runtime::update(now)` animation ticking (`ControlFlowEffect::Poll` while active, settling to `Wait` / `WaitUntil` when idle), smooth mid-flight retargeting, exit-transition mounting lifetime, and automatic `Theme.reduced_motion` instant snapping to `harbor-widget`.

## Affected Surfaces

- `crates/harbor-widget/src/animation.rs` (new module)
- `crates/harbor-widget/src/lib.rs` (public re-exports)
- `crates/harbor-widget/src/view.rs` (`BuildCx` declarative hook/presence API)
- `crates/harbor-widget/src/runtime.rs` (`Runtime::update(now)` animation tick and `ControlFlowEffect` arbitration)
- `crates/harbor-widget/src/signal.rs` (only if hook/dirty subscription integration requires minimal extension)
- Unit and integration tests in `crates/harbor-widget/`

## Approach

Implement easing curves (standard ease-out, ease-in-out, parameterized cubic-bezier) and spring physics primitives in `animation.rs` driven deterministically from `Instant` and `Duration` inputs without wall-clock sleeps. Register active animation handles with the owning `Runtime` through `BuildCx` hooks so `Runtime::update(now)` advances active values, marks subscribed fibers dirty when values change, and arbitrates `ControlFlowEffect::Poll` with external schedule and focused-animation effects ([ADR 0088](../../adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md)).

Support mid-flight retargeting from the current value/velocity, expose presence state so a closing widget/overlay can stay mounted until its close transition settles, and enforce `cx.theme().reduced_motion` by snapping directly to the target value with `0` animation frames and no `Poll` scheduling ([ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)). Keep `wgpu` rendering and `SceneGraph` / `Primitive` untouched.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** `T0002` — Tab rail floating overlays consume this animation API and runtime scheduler contract.
- **Coordination risks:** Preserve existing `Runtime::update(now)` external-schedule and `focused_animation` arbitration behavior so caret blinking and `ExternalSurface` scheduling remain unchanged.

## Acceptance

- [ ] `harbor-widget` exposes platform-neutral non-linear easing curves (including ease-out, ease-in-out, and parameterized cubic-bezier) and spring physics primitives with deterministic unit tests.
- [ ] `BuildCx` exposes a declarative transition hook/API supporting animated numeric values, mid-flight retargeting without discontinuity, and exit-transition presence (staying mounted until close settles).
- [ ] `Runtime::update(now)` advances active animations deterministically, marks subscribed fibers dirty when values change, emits `ControlFlowEffect::Poll` while any animation is active, and automatically returns to `Wait` / `WaitUntil` once all animations settle (zero idle polling).
- [ ] When `Theme.reduced_motion` is `true`, transitions snap immediately to the target value with `0` animation frames and emit no `ControlFlowEffect::Poll`.
- [ ] Existing `EditableText` caret blink and external schedule arbitration tests continue to pass unchanged.
- [ ] `cargo test -p harbor-widget` and `pwsh -NoProfile -File scripts/dev/check_quick.ps1` pass.

## Out of Scope

- Wiring tab rail floating overlays in `harbor-app-ui` (covered by `T0002`).
- Adding offscreen `wgpu` subtree `Opacity` layers or 2D `Transform` primitives.
- Adding animation configuration fields to `config.toml` or `harbor-ipc`.
