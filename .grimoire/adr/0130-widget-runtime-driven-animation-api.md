# Runtime-Driven Declarative Widget Animation API

**Status:** Active
**Date:** 2026-12-22
**Applies to:** `crates/harbor-widget/src/animation.rs`, `crates/harbor-widget/src/runtime.rs`
**Enforced by:** `crates/harbor-widget/src/runtime/animation_tests.rs`
**Revisit when:** Widget animations require scene-level GPU Opacity or 2D Transform passes instead of layout/clipping transitions.

## Context

`harbor-widget` currently has no general-purpose animation API; the only runtime-ticked animation in the widget crate is `EditableText`'s private caret blink via `focused_animation`. Meanwhile, `Runtime::update(now: Instant) -> RuntimeEffects` and `winit::FrameScheduler` already arbitrate `ControlFlowEffect` (`Poll` / `WaitUntil` / `Wait`), and `Theme` already carries `reduced_motion: bool`.

Application overlays—starting with the `Compact` hover-expand flyout and `Hidden` hover popover (Issue #295)—need smooth non-linear open and close transitions without duplicating `about_to_wait` timer boilerplate across consumers or breaking `BackdropFilter` liquid-glass rendering.

Alternatives considered:

1. **Pure math/controller layer with application-owned `about_to_wait` timers:** Rejected because it duplicates scheduling boilerplate across consumers and weakens reusable widget ownership ([ADR 0064](./0064-widget-and-application-component-ownership.md)).
2. **Adding offscreen `wgpu` subtree `Opacity` layers or 2D `Transform` primitives immediately:** Deferred because it increases renderer complexity and `BackdropFilter` compositing risk when layout dimensions/offsets combined with rounded clipping (`ClipBehavior`) satisfy the immediate overlay transition requirements.

## Decision

Introduce a reusable, platform-neutral animation module in `harbor-widget` providing non-linear easing curves (including parameterized cubic-bezier) and spring physics primitives, paired with a `BuildCx` declarative transition hook/API integrated directly into `Runtime::update(now: Instant) -> RuntimeEffects`.

- `Runtime` owns animation ticking using the caller-supplied `now: Instant`, marks subscribed fibers dirty when animated values change, and emits `ControlFlowEffect::Poll` while any animation is active, automatically returning to `Wait` / `WaitUntil` once all animations settle (zero idle CPU spin).
- The transition API supports smooth mid-flight retargeting (interrupting an opening or closing animation reverses smoothly from the current value/velocity without jumping) and exit-transition mounting lifetime (keeping a closing `Portal` or overlay mounted until the close transition settles, then unmounting cleanly).
- `Runtime` / the hook automatically honors `cx.theme().reduced_motion` (`Theme.reduced_motion`), snapping immediately to the target value with `0` animation frames and no `Poll` scheduling.
- Initial transitions animate layout dimensions/offsets and rounded clipping (`ClipBehavior`) rather than adding offscreen `wgpu` `Opacity` or 2D `Transform` GPU passes.

## Consequences

- Any `harbor-widget` consumer can declare retargetable non-linear transitions with zero manual host-timer wiring, keeping generic mechanism ownership in `harbor-widget` ([ADR 0064](./0064-widget-and-application-component-ownership.md)) and reusing the host scheduling contract ([ADR 0088](./0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md)).
- Settled trees emit zero `Poll` frames, preserving idle efficiency, and `reduced_motion` behavior stays consistent across all animated widgets ([ADR 0121](./0121-application-appearance-presets-and-accessibility-fallbacks.md)).
- Scene-level `Opacity` and 2D `Transform` GPU layers remain deferred; adding them later will require a separate architectural decision addressing `BackdropFilter` compositing.
