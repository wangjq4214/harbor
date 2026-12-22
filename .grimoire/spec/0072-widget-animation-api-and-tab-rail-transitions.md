# Widget Animation API and Tab Rail Floating Overlay Transitions

**Spec ID:** 0072
**Status:** Implemented
**Date:** 2026-12-22
**Sources:** Conversation refinement (`grimoire-refine`), [Spec 0071](./0071-enhanced-tab-rail-interaction.md), [ADR 0064](../adr/0064-widget-and-application-component-ownership.md), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0088](../adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md), [ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md)

## Requirements

- **Reusable `harbor-widget` animation primitives (`harbor-widget`):**
  - Provide platform-neutral non-linear easing curves (at least standard ease-out, ease-in-out, and parameterized cubic-bezier) and spring physics primitives.
  - Evaluate transitions deterministically from caller-supplied `Instant` and `Duration` inputs so unit tests run without wall-clock sleeps.
- **Declarative `BuildCx` and `Runtime::update(now)` integration (`harbor-widget`):**
  - Provide a declarative `BuildCx`-integrated transition hook/API (e.g., animated value hook or transition helper) that advances active animations during `Runtime::update(now: Instant) -> RuntimeEffects`.
  - Mark subscribed fibers dirty whenever animated values advance so layout and paint reflect the new frame automatically.
  - Emit `ControlFlowEffect::Poll` while any animation is active, and automatically return to `Wait` / `WaitUntil` once all animations settle (zero idle CPU spin).
  - Support smooth mid-flight retargeting: interrupting an opening or closing animation reverses smoothly from the current value/velocity without jumping.
  - Support exit-transition mounting lifetime: keep a closing `Portal` / overlay mounted until its close transition settles, then unmount cleanly.
- **Accessibility (`reduced_motion`):**
  - Automatically honor `cx.theme().reduced_motion` (`Theme.reduced_motion`), snapping immediately to the target value with `0` animation frames and no `ControlFlowEffect::Poll` scheduling.
- **Tab rail floating overlay non-linear transitions (`harbor-app-ui`):**
  - Apply non-linear transitions **only** to floating `Portal` overlays — the `Compact` hover-expand flyout and the `Hidden` hover popover — preserving zero terminal reflow.
  - Animate layout dimensions/offsets (`SizedBox` / `Align` / `Insets`) combined with rounded clipping (`ClipBehavior`), **without** modifying the `wgpu` rendering pipeline to add offscreen subtree `Opacity` layers or 2D `Transform` primitives.
  - **`Compact` hover-expand flyout:** animate non-linearly between compact width (`56dp`) and expanded width (`200dp`) with clipping inside its `Portal`, keeping terminal viewport width unchanged and preserving the `150ms` hover dwell, drag/context-menu hold guards, and mid-flight hover re-entry retargeting.
  - **`Hidden` hover popover:** animate non-linearly on open and close via layout geometry/offset and rounded clipping inside its `Portal`, unmounting cleanly once the close transition settles, while preserving the attention badge, `150ms` hover dwell, drag/context-menu hold guards, click-to-restore, and `reduced_transparency` / `HighContrast` degradation (`0` `BackdropFilter` nodes).
  - **Responsive immediate dismissal:** immediate-dismiss triggers (`Escape`, exclusive popup opening, activating a tab in the `Hidden` popover, or clicking Restore/Pin) remain responsive and never block input.

## Solution

Add a platform-neutral animation module in `crates/harbor-widget/src/animation.rs` (re-exported from `crates/harbor-widget/src/lib.rs`) implementing easing curves (including parameterized cubic-bezier) and spring physics primitives alongside runtime-tracked animation state. Integrate the declarative transition hook/API into `BuildCx` (`crates/harbor-widget/src/view.rs`) and advance active animations inside `Runtime::update(now)` (`crates/harbor-widget/src/runtime.rs`), arbitrating `ControlFlowEffect::Poll` with existing external schedule and focused-animation effects ([ADR 0088](../adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md), [ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md)).

In `crates/harbor-app-ui/src/tab_rail.rs`, consume the widget animation API inside `tab_rail` and `hidden_rail_portal` (preserving `harbor_widget::view!`, `Portal`, and `GlassAppearance` per [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), and [ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)). Drive target open/closed state from `RailHoverController` without changing its `150ms` dwell contract from [Spec 0071](./0071-enhanced-tab-rail-interaction.md), and keep closing overlays mounted until the exit transition settles while allowing mid-flight pointer re-entry to retarget immediately back to open.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Animation primitives & declarative hook | `crates/harbor-widget/src/{animation.rs, view.rs, lib.rs}` → widget consumers | Curve/spring configuration, target value or presence boolean, `cx.theme().reduced_motion`, fiber hook slot | Current interpolated value, active/settled state, exit-transition presence flag, and mid-flight retargeting without visual jump |
| Runtime animation tick & scheduling | `crates/harbor-widget/src/runtime.rs` ↔ `winit::FrameScheduler` | Caller-supplied `now: Instant` on `Runtime::update(now)` | Deterministic per-turn animation progression, dirty fiber invalidation on change, `ControlFlowEffect::Poll` while active, and automatic settlement to `Wait` / `WaitUntil` when idle |
| Tab rail floating overlay transitions | `crates/harbor-app-ui/src/tab_rail.rs` → `harbor-widget` animation API, `Portal`, `GlassAppearance`, `RailHoverController` | `RailPresentation`, `RailHoverController` open/closed target after `150ms` dwell, hold guards, `ResolvedAppearance` | Non-linear clipped layout transitions for `Compact` flyout (`56dp ↔ 200dp`) and `Hidden` popover, zero terminal reflow, delayed unmount on close settle, responsive immediate dismissal, and `0` `BackdropFilter` nodes when `opaque_surfaces()` is true |

## End-to-End Tests

### Non-linear progression and settlement to idle
- **Given:** A mounted widget declares an animated transition using a non-linear curve or spring with `reduced_motion == false`.
- **When:** The target value changes and `Runtime::update(now)` is called at deterministic increasing `Instant` timestamps through completion.
- **Then:** Intermediate values follow the non-linear curve/spring (not linear steps), subscribed fibers rebuild/repaint on change, `RuntimeEffects.control_flow` is `Poll` while active, and once settled it returns to `Wait` (or the remaining host/runtime `WaitUntil`) with no further dirty rebuilds.

### Mid-flight retargeting on hover exit and re-entry
- **Given:** A floating tab rail overlay is mid-way through opening or closing.
- **When:** The target flips to the opposite state before the animation settles (e.g., pointer leaves and re-enters before close completes).
- **Then:** The animation reverses smoothly from its current value/velocity without jumping to `0` or `1`, and a closing overlay stays mounted and retargets back to open without premature unmount.

### Compact hover-expand flyout transition with zero terminal reflow
- **Given:** The tab rail is docked in `Compact` mode (`56dp`) with `reduced_motion == false`.
- **When:** The pointer hovers over the compact rail for `150ms`, the animation advances through intermediate frames to settled open, and then the pointer leaves both rail and flyout for `150ms` through settled close.
- **Then:** The flyout `Portal` expands and collapses non-linearly between `56dp` and `200dp` with clipping, unmounts cleanly after closing settles, and terminal viewport width remains completely unchanged throughout.

### Hidden hover popover transition, exit unmount, and immediate dismissal
- **Given:** The tab rail is `Hidden` with `reduced_motion == false`.
- **When:** The pointer hovers over the floating button for `150ms` to open the popover, then leaves for `150ms` to close; repeat and press `Escape` or click a tab inside the popover (or click Restore/Pin).
- **Then:** Hover open/close transitions animate non-linearly via layout geometry/offset and rounded clipping inside `Portal` with clean unmount after close settles; `Escape`, exclusive popup open, tab activation, and Restore/Pin dismiss immediately or interrupt cleanly without blocking input.

### Reduced motion instant snap and opaque-surface degradation
- **Given:** `reduced_motion == true` (and separately `opaque_surfaces() == true` via `reduced_transparency` or `HighContrast`).
- **When:** The `Compact` flyout or `Hidden` popover opens and closes.
- **Then:** Under `reduced_motion`, transitions snap immediately to target state in `0` animation frames with no `ControlFlowEffect::Poll`; under `opaque_surfaces()`, overlays remain opaque and emit `0` `BackdropFilter` nodes throughout the transition lifecycle.

## Decisions

- **Choice:** Scope tab expansion animations strictly to floating `Portal` overlays (`Compact` hover-expand flyout and `Hidden` hover popover), excluding docked width transitions and `Tab Group` collapse/expand.
  - **Reason/source:** Confirmed by the user during `grimoire-refine`; guarantees zero terminal reflow and keeps scope bounded.
- **Choice:** Animate layout dimensions/offsets and rounded clipping (`ClipBehavior`) without modifying the `wgpu` pipeline to add offscreen subtree `Opacity` layers or 2D `Transform` primitives.
  - **Reason/source:** Confirmed by the user during `grimoire-refine`; preserves compatibility with `BackdropFilter` liquid glass and avoids extra offscreen compositing passes ([ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md)).
- **Choice:** Build a runtime-driven declarative animation API in `harbor-widget` (curves/springs, `BuildCx` hook/presence, `Runtime::update(now)` ticking, `Poll` ↔ `Wait` scheduling, mid-flight retargeting, exit-transition mounting lifetime, and automatic `Theme.reduced_motion` snapping).
  - **Reason/source:** Confirmed by the user during `grimoire-refine`; follows [ADR 0064](../adr/0064-widget-and-application-component-ownership.md), [ADR 0088](../adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), and [ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md).
- **Provisional assumptions (low-risk, reversible):**
  - Default curve/timing for tab rail overlays: snappy ease-out cubic-bezier (e.g., `cubic-bezier(0.22, 1.0, 0.36, 1.0)` around `180–220ms`) or critically damped spring with no overshoot; exact constants can be tuned during implementation/visual review without changing the API contract.
  - While a closing exit animation is running, pointer re-entry on the trigger or overlay immediately retargets back to open without waiting for unmount; immediate-dismiss triggers (`Escape`, exclusive popup open, tab activation in `Hidden` popover, or clicking Restore/Pin) either snap-dismiss or interrupt cleanly without blocking input.

## Test Plan

- **Unit and runtime tests (`crates/harbor-widget`):**
  - Easing curve evaluation (endpoints `0.0` / `1.0`, monotonic/expected non-linear curvature, parameterized cubic-bezier) and spring physics convergence/velocity continuity.
  - `Runtime::update(now)` deterministic ticking: dirty invalidation on change, `ControlFlowEffect::Poll` while active, transition to `Wait` / `WaitUntil` once settled, arbitration alongside external schedule / focused animation effects.
  - Mid-flight retargeting without discontinuity (for both curve and spring modes) and exit-transition presence staying mounted until close settles.
  - `Theme.reduced_motion == true` snapping immediately with `0` animation frames and no `Poll` scheduling.
- **UI and workspace tests (`crates/harbor-app-ui`):**
  - `Compact` flyout `56dp ↔ 200dp` clipped non-linear transition with zero terminal viewport width change and `150ms` hover dwell preservation.
  - `Hidden` popover clipped non-linear open/close transition, delayed unmount until close settles, attention badge continuity, and drag/menu hold guards.
  - Mid-flight hover exit → re-entry reversal and immediate-dismiss responsiveness (`Escape`, exclusive popup, tab activate, Restore/Pin).
  - `reduced_motion` instant snap and `opaque_surfaces()` emitting `0` `BackdropFilter` nodes across active transition frames.
- **GPU / visual check:**
  - `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`
- **Quality gate:**
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`

## Out of Scope

- Docked tab rail width animations (`Expanded 200dp` ↔ `Compact 56dp` ↔ `Hidden 0dp`) that would trigger terminal/PTY reflow.
- `Tab Group` `Disclosure` collapse/expand animations.
- Modifying the `wgpu` rendering pipeline for offscreen subtree `Opacity` layers or 2D `Transform` primitives.
- Adding animation duration/curve preferences to `config.toml` or `harbor-ipc`.

## Future Evolution

- Reusing the `harbor-widget` animation API for `Tab Group` `Disclosure` transitions, notification cards, or other popovers once tab rail overlay transitions are verified.
- Adding scene-level `Opacity` or 2D `Transform` GPU layers under a separate ADR if future transitions require effects beyond layout geometry and rounded clipping.
