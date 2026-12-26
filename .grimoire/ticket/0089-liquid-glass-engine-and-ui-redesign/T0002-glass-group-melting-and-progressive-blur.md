# Multi-Shape SDF Melting (`GlassGroup`) and Directional `ProgressiveBlur`

**Ticket ID:** T0002
**Source:** [Spec 0089](../../spec/0089-liquid-glass-engine-and-ui-redesign.md) (R2.1, R2.2), [ADR 0146](../../adr/0146-full-native-liquid-glass-engine-and-compositing.md)
**Status:** Todo

## Goal

Enable up to 8 glass shapes to melt seamlessly into one unified SDF contour (`GlassGroup` with `melt` and Clark-formula `soft`), and add a 5-band directional `ProgressiveBlur` primitive and widget sampling the shared Mipmap pyramid for smooth scroll-edge transitions.

## Affected Surfaces

- `crates/harbor-widget/src/scene/primitive.rs` (multi-shape array up to 8 shapes + `melt`/`soft` fields; `Primitive::ProgressiveBlur` variant)
- `crates/harbor-widget/src/renderer/backdrop.wgsl` (`field(p)` multi-shape loop with smooth-union `melt` and Clark `soft`; 5-band directional `fs_progressive_blur` fragment entry)
- `crates/harbor-widget/src/renderer/backdrop.rs` (packing multi-shape uniforms, union bounding crop/outset computation, and progressive blur pipeline)
- `crates/harbor-widget/src/widgets/glass_group.rs` & `crates/harbor-widget/src/widgets/progressive_blur.rs` (new `view!`-compatible widgets)
- `crates/harbor-widget/src/widgets.rs`, `lib.rs`, `prelude.rs`
- `crates/harbor-widget/examples/glass_gallery.rs` (add `GlassGroup` & `ProgressiveBlur` showcase section)

## Approach

- Extend `field(p)` in `backdrop.wgsl` to iterate up to `SHAPES = 8`, supporting both smooth-union `melt` (modulated by opposing normals, matching upstream `glass.frag`) and Clark-formula `soft` distance-field blurring (required for later `Morph` menu transitions).
- Implement `GlassGroup` so member glass widgets register their laid-out geometry into a shared group context; the group emits one merged glass primitive covering the union bounding box (+ outset) while suppressing redundant individual backdrop draws for grouped members.
- Port upstream `frost.frag`'s 5-band smoothstep blur radius weights (`share`, `reach`) for `top`/`right`/`bottom`/`left` edges sampling the shared Mipmap pyramid, exposed as a `SingleChild` `ProgressiveBlur` widget that does not alter child layout or hit testing.

## Dependencies and Coordination

- **Blocked by:** T0001 (requires shared Mipmap pyramid and unified SDF glass shader).
- **Blocks:** T0005, T0006, T0007, T0008.
- **Coordination risks:** Shares `backdrop.rs`, `backdrop.wgsl`, `primitive.rs`, and `examples/glass_gallery.rs` with T0003 and T0004; keep shape/progressive-blur uniform slots orthogonal to readback and `uContent` slots, and append the gallery section cleanly in its own tab/module.

## Acceptance

- [ ] Unit tests validate `GlassGroup` shape collection (1–8 shapes, overflow handling, `melt`/`soft` validation) and `ProgressiveBlur` edge parameter validation (`>= 0`, finite) without altering child layout or hit testing.
- [ ] WARP GPU tests confirm two adjacent shapes inside a `GlassGroup` (`melt > 0`) fuse into a continuous contour with shared rim highlight and drop shadow, and `soft > 0` smoothly softens/blends two overlapping shapes.
- [ ] WARP GPU tests confirm `ProgressiveBlur` increases blur smoothly along configured `top`/`right`/`bottom`/`left` bands with zero hard seams and leaves interior content outside the band sharp.
- [ ] `cargo run -p harbor-widget --features winit --example glass_gallery` visually verifies adjacent shapes inside `GlassGroup` fusing with adjustable/demonstrated `melt` and `soft`, and `ProgressiveBlur` smoothly fading scrolled rows along configured edge bands while interior rows remain sharp.

## Out of Scope

- `Morph` menu animation orchestration (T0005 / T0006).
- Wiring `GlassGroup` / `ProgressiveBlur` into `harbor-app-ui` Tab Rail or Command Palette (T0007 / T0008).
