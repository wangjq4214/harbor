# Shared Mipmap Blur Pyramid and Full iOS 27 Optics Shader

**Ticket ID:** T0001
**Source:** [Spec 0089](../../spec/0089-liquid-glass-engine-and-ui-redesign.md) (R1.1–R1.4, R7.3), [ADR 0146](../../adr/0146-full-native-liquid-glass-engine-and-compositing.md)
**Status:** Todo

## Goal

Replace `harbor-widget`'s legacy per-filter separable blur/frost pipeline with a shared 13-tap diamond Mipmap blur pyramid, interpolable iOS 27 `GlassRecipe` optics (`Regular`, `Clear`, `Lens`, `Knob`, `Thumb`), 3×4 `tone_matrix`/`tint_matrix` transforms, and a single-pass WGSL glass shader delivering Apple continuous-curvature corners (Squircle), depth-dependent blur, dual-ray refraction + `ovalization`, large-surface edge color bleed, vivid saturation/gain rim highlights, outward hairline, integrated inner ring + drop shadow (layout-neutral outset), and pointer `glow`.

## Affected Surfaces

- `crates/harbor-widget/src/glass/optics.rs` (new: `GlassRecipe`, size interpolation, `tone_matrix`, `tint_matrix`, `outset`, `reach`, backdrop density helpers)
- `crates/harbor-widget/src/renderer/backdrop.rs` (shared Mipmap pyramid pool, outset-aware scissor/cache geometry, uniform packing)
- `crates/harbor-widget/src/renderer/backdrop.wgsl` (13-tap diamond mip downsample pass + full single-pass iOS 27 glass shader, preserving upstream MIT copyright/permission header)
- `crates/harbor-widget/src/scene/primitive.rs` & `crates/harbor-widget/src/runtime/frame_encoder.rs` (outset-aware damage bounds & cache invalidation; backward compatibility for legacy blur/material path during transition)
- `crates/harbor-widget/src/widgets/backdrop_filter.rs`
- `crates/harbor-widget/examples/glass_gallery.rs` (new permanent interactive `winit` sandbox with Optics section) & `crates/harbor-widget/Cargo.toml` (`[[example]] name = "glass_gallery" required-features = ["winit"]`)

## Approach

- Implement a 13-tap diamond downsample pass (QuartzCore weights from upstream `blur.frag`) populating mip levels of a pooled backdrop pyramid texture so all glass reads use single-tap `textureSampleLevel(..., lod)`.
- Pack `GlassRecipe` as a flat `f32` vector with deterministic `mix_recipes(from, to, t)` interpolation and cached per-`(material, side, dark, scale)` generation.
- Port `corner()` Squircle SDF, `blurAt(distance)`, `inner`/`outer` dual-ray refraction, `bleed`, `rim()`, `lobe()`/`shine()` vivid highlights, `ring`, `shadow`, and `glow` into WGSL while preserving `to_srgb`/`to_linear` and premultiplied-alpha invariants across sRGB and non-sRGB render targets.
- Expand destination scissor and cached output bounds by `outset(recipe)` without changing widget layout or hit-test geometry; ensure zero glass primitives still allocate `0` offscreen textures and `0` passes.
- Scaffold the permanent interactive `crates/harbor-widget/examples/glass_gallery.rs` sandbox (`required-features = ["winit"]` in `Cargo.toml`) featuring high-contrast/colorful background switching, `Dark`/`Light`/`HighContrast`/`reduced_transparency`/`reduced_motion` toggles, and an Optics showcase (`Regular`/`Clear` cards, Squircle corners, refraction, edge bleed, vivid rim, shadow/ring, pointer `glow`), organized into clean modular sections/tabs so T0002–T0006 and T0009 can register their own demos independently.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0002, T0003, T0004, T0006.
- **Coordination risks:** Downstream tickets T0002, T0003, and T0004 extend `backdrop.rs`, `backdrop.wgsl`, and `Primitive`, and T0002–T0006 + T0009 append sections to `glass_gallery.rs`; design the uniform buffer, `BackdropRenderer` pyramid ownership, and gallery section registration cleanly so multi-shape arrays, async readback, `uContent` bindings, and new demo tabs attach without rewriting T0001.

## Acceptance

- [ ] Unit tests verify `GlassRecipe` finiteness, size interpolation (`64–160 dp`), `mix_recipes`, `tone_matrix`, `tint_matrix`, and `outset`/`reach` bounds across `1.0x`, `1.5x`, and `2.0x` DPI scales.
- [ ] WARP GPU tests (`HARBOR_TEST_GPU=dx12-warp`, `gpu::`) confirm: Mipmap pyramid generation matches expected progressive softening; Squircle corners, `Regular` and `Clear` recipes, dual-ray refraction, edge bleed, vivid rim highlights, integrated drop shadow/inner ring (within outset bounds), and pointer `glow` render cleanly on both sRGB and non-sRGB targets.
- [ ] Outset expansion does not alter layout size or hit-test results, and static-frame caching (`CachedFilterOutput`) invalidates accurately when damage intersects the expanded crop/outset region.
- [ ] `cargo run -p harbor-widget --features winit --example glass_gallery` launches cleanly and visually demonstrates `Regular`/`Clear` glass cards, Squircle corners, dual-ray refraction, edge bleed, vivid rim, integrated drop shadow/inner ring, pointer `glow`, and opaque/reduced-motion toggles over selectable high-contrast/colorful backdrops.
- [ ] Existing workspace WARP `gpu::` regression (`$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`) passes so the transitional legacy compatibility path does not regress current `harbor-app-ui` rendering.
- [ ] Zero active glass primitives allocate `0` offscreen backdrop bytes and encode `0` blur/glass passes.
- [ ] Upstream `Glass-HQ/liquid-glass` MIT copyright and permission notices are preserved on adapted files.

## Out of Scope

- Multi-shape SDF melting (`GlassGroup`) and `ProgressiveBlur` (T0002).
- Async GPU luminance readback (`Auto Tone`) (T0003).
- 2D visual `Transform` and `uContent` lens foreground capture (T0004).
