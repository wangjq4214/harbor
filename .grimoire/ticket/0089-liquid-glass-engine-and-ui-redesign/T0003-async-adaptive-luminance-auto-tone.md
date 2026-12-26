# Asynchronous Local Background Luminance Adaptation (`Auto Tone`)

**Ticket ID:** T0003
**Source:** [Spec 0089](../../spec/0089-liquid-glass-engine-and-ui-redesign.md) (R3.1, R3.2), [ADR 0146](../../adr/0146-full-native-liquid-glass-engine-and-compositing.md)
**Status:** Todo

## Goal

Enable eligible small, untinted glass surfaces (`shortest side <= 88 dp`, `appearance == Auto`) to measure the actual luminance behind them asynchronously from the lowest Mipmap level, switch light/dark tone with hysteresis, smoothly transition `darkness` over `0.3 s`, and propagate resolved `GlassTone` to descendant labels and icons.

## Affected Surfaces

- `crates/harbor-widget/src/renderer/backdrop.rs` (ring-buffered non-blocking staging buffers copying lowest-mip footprint + `poll_luminance_readings()`)
- `crates/harbor-widget/src/runtime.rs` & `crates/harbor-widget/src/runtime/frame_encoder.rs` (surface luma delivery, `darkness` transition ticking via `Runtime::update(now)`, `ControlFlowEffect::Poll` while transitioning)
- `crates/harbor-widget/src/glass/tone.rs` (new: `GlassAppearanceMode::Auto/Light/Dark`, `GlassTone::Light/Dark`, hysteresis state machine, `BuildCx` descendant tone access)
- `crates/harbor-widget/src/view.rs`
- `crates/harbor-widget/examples/glass_gallery.rs` (add `Auto Tone` dark/bright backdrop showcase section)

## Approach

- During `BackdropRenderer` encoding for surfaces flagged `meter == true` (eligible small untinted `Auto` surfaces whose backdrop changed), copy the surface's projected rectangle from the lowest Mipmap level into a small ring-buffered `COPY_DST | MAP_READ` staging buffer.
- After queue submission, initiate `map_async` without calling blocking `Maintain::Wait`; on subsequent frames, poll completed buffers via `Maintain::Poll`, compute premultiplied-alpha-weighted luminance (`0.2126 R + 0.7152 G + 0.0722 B`), and feed `(surface_id, luma)` back to `Runtime`.
- Apply upstream hysteresis thresholds (`[0.1, 0.3]` when base scheme is light; `[0.7, 0.9]` when base scheme is dark) and advance `darkness` at `dt / 0.3` (snapping immediately under `Theme.reduced_motion`), blending `mix_recipes(light, dark, darkness)` and exposing `GlassTone` to descendants via `BuildCx`.

## Dependencies and Coordination

- **Blocked by:** T0001 (requires Mipmap pyramid lowest-mip target and interpolable `GlassRecipe`).
- **Blocks:** T0006.
- **Coordination risks:** Shares `backdrop.rs`, `frame_encoder.rs`, and `examples/glass_gallery.rs` with T0002 and T0004; keep luminance readback isolated in a dedicated `LumaMeter` helper struct owned by `BackdropRenderer`, and append the gallery section cleanly in its own tab/module.

## Acceptance

- [ ] Unit tests verify eligibility (`shortest side <= 88 dp`, `Auto`, untinted), hysteresis stability across boundary jitter (`[0.1, 0.3]` / `[0.7, 0.9]`), `0.3 s` `darkness` convergence, `reduced_motion` immediate snap, and zero `Poll` frames once settled.
- [ ] WARP GPU tests confirm a small untinted `Auto` glass surface placed over a dark backdrop resolves `GlassTone::Dark`, flips to `GlassTone::Light` when moved over a bright backdrop, and never deadlocks or blocks frame submission.
- [ ] Descendant widgets reading `GlassTone` rebuild cleanly when the tone flips without triggering infinite rebuild loops.
- [ ] `cargo run -p harbor-widget --features winit --example glass_gallery` visually verifies a small untinted `Auto` glass surface over dark vs. bright backdrops smoothly flipping tone over ~`0.3 s` (snapping immediately under `reduced_motion`) and adapting descendant label contrast without frame stalls.

## Out of Scope

- Replacing global `ResolvedAppearancePreset` for large panels (`> 88 dp`) or tinted surfaces.
- Product-level color token tuning in `harbor-app-ui` (T0007).
