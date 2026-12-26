# Layout-Neutral 2D Visual `Transform` and Lens Foreground Capture (`uContent`)

**Ticket ID:** T0004
**Source:** [Spec 0089](../../spec/0089-liquid-glass-engine-and-ui-redesign.md) (R4.1, R4.2), [ADR 0146](../../adr/0146-full-native-liquid-glass-engine-and-compositing.md)
**Status:** Todo

## Goal

Extend `harbor-widget`'s scene and frame encoder (resolving [ADR 0130](../../adr/0130-widget-runtime-driven-animation-api.md)'s deferred compositing boundary) with layout-neutral 2D visual `Transform` (`scale_x`, `scale_y`, `translate`, zero-resampling at identity) and scoped foreground lens content capture (`uContent`) enabling independent label refraction and 7-tap RGB chromatic edge fringe in `glass.wgsl`.

## Affected Surfaces

- `crates/harbor-widget/src/scene.rs` & `crates/harbor-widget/src/scene/primitive.rs` (`VisualTransform` metadata / scoped lens content capture markers)
- `crates/harbor-widget/src/renderer/quad.rs`, `crates/harbor-widget/src/renderer/text_renderer.rs`, `crates/harbor-widget/src/renderer/backdrop.rs`, `crates/harbor-widget/src/renderer/backdrop.wgsl`
- `crates/harbor-widget/src/runtime/frame_encoder.rs` (transform propagation, damage bounds under transform, `uContent` scratch target encoding)
- `crates/harbor-widget/src/widgets/transform.rs` (new `SingleChild` visual transform widget)
- `crates/harbor-widget/examples/glass_gallery.rs` (add `VisualTransform` & `Lens` `uContent` refraction/fringe section)

## Approach

- Introduce `VisualTransform { origin, scale_x, scale_y, translate_x, translate_y }` (validated finite, positive scales) propagated through `SceneItem` paint collection without altering layout or triggering relayout.
- When `VisualTransform::is_identity()` is true, bypass any matrix/resampling work in `QuadRenderer` and `TextRenderer` so resting UI text, icons, and terminal glyphs stay pixel-exact.
- Add a scoped `LensContentCapture` pass in `frame_encoder.rs`: when a lifted lens primitive declares captured foreground content, render that scoped subtree into a pooled scratch texture (`uContent`) aligned with the backdrop area, bind `uContent` into `BackdropRenderer`, and execute the `lens()` + 7-tap RGB `fringed()` path in `backdrop.wgsl`.
- Ensure terminal `ExternalSurface` primitives are never placed inside a non-identity `VisualTransform` or lens capture scope.

## Dependencies and Coordination

- **Blocked by:** T0001 (requires upgraded `glass.wgsl` recipe/uniform layout and outset-aware `frame_encoder` compositing).
- **Blocks:** T0005, T0006.
- **Coordination risks:** Shares `frame_encoder.rs`, `backdrop.wgsl`, and `examples/glass_gallery.rs` with T0002 and T0003; reserve binding slot for `uContent` texture/flag cleanly in `BackdropRenderer`'s bind group layout, and append the gallery section cleanly in its own tab/module.

## Acceptance

- [ ] Unit tests verify `VisualTransform` validation, identity fast-path detection, transformed damage bounding boxes, and preservation of layout dimensions.
- [ ] WARP GPU tests confirm identity `VisualTransform` produces pixel-identical output to untransformed text/quads/glass, while non-identity `scale`/`translate` moves and scales glass + child labels in lockstep without clipping artifacts.
- [ ] WARP GPU tests confirm a lifted `Lens` primitive with `uContent` visibly bends/magnifies captured foreground labels independently of the background behind the control and renders 7-tap RGB chromatic edge fringe along its outer band.
- [ ] `cargo run -p harbor-widget --features winit --example glass_gallery` visually verifies identity `VisualTransform` keeps resting text sharp, non-identity `scale`/`translate` moves glass and labels in lockstep, and a lifted `Lens` with `uContent` visibly magnifies/refracts captured labels with chromatic edge fringe.

## Out of Scope

- Arbitrary 3D perspective projections or rotation matrices not required by `Glass-HQ/liquid-glass`.
- Spring physics and gesture controllers driving transforms (T0005).
