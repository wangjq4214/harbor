# Follow-Up Reusable Primitives: `GlassSwitch`, `GlassSlider`, and `GlassPad`

**Ticket ID:** T0009
**Source:** [Spec 0089](../../spec/0089-liquid-glass-engine-and-ui-redesign.md) (R5.2), [ADR 0146](../../adr/0146-full-native-liquid-glass-engine-and-compositing.md)
**Status:** Todo

## Goal

Complete 1:1 reusable widget parity with `Glass-HQ/liquid-glass` in `harbor-widget` by implementing `GlassSwitch`, `GlassSlider` (velocity coasting, tick detents, end-of-track rubber-banding), and `GlassPad` (2D handle slider) atop the `Lens`, `Drift`, and `Flex` engine primitives.

## Affected Surfaces

- `crates/harbor-widget/src/widgets/glass_switch.rs` (new: draggable thumb lifting into `Knob` lens, sliding color track strip, click-toggle + drag-threshold commit)
- `crates/harbor-widget/src/widgets/glass_slider.rs` (new: draggable thumb lifting into `Thumb` lens, `min`/`max`/`step`/`ticks`, flick coasting, `on_change` + `on_commit`, end-of-track rubber-band stretch)
- `crates/harbor-widget/src/widgets/glass_pad.rs` (new: 2D `{ x, y }` `[0.0..=1.0]` slider with lifted handle lens and optional custom fill)
- `crates/harbor-widget/src/widgets.rs`, `lib.rs`, `prelude.rs`
- `crates/harbor-widget/examples/glass_gallery.rs` (add `GlassSwitch`, `GlassSlider`, and `GlassPad` interactive showcase section)

## Approach

- Port upstream `controls/switch.ts`, `controls/slider.ts`, and `controls/pad.ts` interaction semantics onto Harbor's `DragRecognizer`, `SpringSpec`, `Lens`, `Drift`, and `Flex` controllers.
- Support keyboard accessibility (Space/Enter toggle on `GlassSwitch`; Arrow/Home/End/PageUp/PageDown stepping on `GlassSlider` and `GlassPad`), disabled states, `Theme.reduced_motion` immediate snapping, and opaque/HighContrast theme rendering (`0` glass primitives when glass is disabled).

## Dependencies and Coordination

- **Blocked by:** T0006 (shares `Lens`/`Drift`/`Flex` widget conventions and exports).
- **Blocks:** None (can proceed in parallel with T0007/T0008 or after T0010).
- **Coordination risks:** Re-export additions in `crates/harbor-widget/src/widgets.rs`, `lib.rs`, and `prelude.rs` may touch the same files as T0007/T0008 if developed concurrently; keep module exports cleanly separated.

## Acceptance

- [ ] Unit and runtime interaction tests verify controlled state updates, pointer drag/click/keyboard behavior, flick coasting & tick snapping (`GlassSlider`), 2D clamping (`GlassPad`), `reduced_motion` zero-poll snapping, and opaque/HighContrast fallback for all three widgets.
- [ ] WARP GPU tests verify resting and lifted-lens visual states (`Knob` and `Thumb` recipes) for `GlassSwitch`, `GlassSlider`, and `GlassPad` without clipping or shader artifacts.
- [ ] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes cleanly.
- [ ] `cargo run -p harbor-widget --features winit --example glass_gallery` interactively verifies `GlassSwitch`, `GlassSlider` (flick coasting, tick detents, end-of-track rubber-banding), and `GlassPad` (2D handle) in resting and lifted-lens states as well as `reduced_motion` and opaque fallback.

## Out of Scope

- Wiring `GlassSwitch`, `GlassSlider`, or `GlassPad` into Harbor terminal workspace screens or `config.toml`.
