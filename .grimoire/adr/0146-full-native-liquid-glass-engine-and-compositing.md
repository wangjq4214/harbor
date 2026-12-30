# Full Native Liquid Glass Engine, Subtree Transforms, and Lens Capture

**Status:** Active
**Date:** 2026-12-26
**Supersedes:** [0076-native-liquid-glass-material-port](./0076-native-liquid-glass-material-port.md)
**Applies to:** `crates/harbor-widget/src/renderer/backdrop.rs`, `crates/harbor-widget/src/renderer/backdrop/`, `crates/harbor-widget/src/renderer/backdrop.wgsl`, `crates/harbor-widget/src/glass/optics.rs`, `crates/harbor-widget/src/glass/motion.rs`, `crates/harbor-widget/src/glass/tone.rs`, `crates/harbor-widget/src/widgets/`
**Enforced by:** `crates/harbor-widget/tests/auto_tone.rs`, `crates/harbor-widget/tests/glass_controls.rs`, `crates/harbor-widget/tests/glass_followup_controls.rs`, `crates/harbor-widget/tests/quad_renderer/gpu/backdrop.rs`
**Revisit when:** `harbor-widget` replaces the shared wgpu Mipmap blur pyramid or removes native in-window Liquid Glass optics, transforms, or motion controls.
**Related:** [0070-shared-application-glass-presets-with-local-overrides](./0070-shared-application-glass-presets-with-local-overrides.md), [0121-application-appearance-presets-and-accessibility-fallbacks](./0121-application-appearance-presets-and-accessibility-fallbacks.md), [0130-widget-runtime-driven-animation-api](./0130-widget-runtime-driven-animation-api.md), [0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget](./0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)
**Note (2026-12-30):** Filter region/entry helpers and tests moved from `renderer/backdrop.rs` into `crates/harbor-widget/src/renderer/backdrop/{entry,tests}.rs` with unchanged optics, pyramid, and caching behavior.

## Context

[ADR 0076](./0076-native-liquid-glass-material-port.md) ported an early static material subset of `Glass-HQ/liquid-glass` (commit `a4331da8`) into `harbor-widget`'s `BackdropFilter` renderer (circular corners, fixed two-pass separable Gaussian blur + frost, single-layer edge refraction, quadratic tone curve, and additive white rim highlights). Since then, upstream `Glass-HQ/liquid-glass` evolved into an iOS 27 QuartzCore-modeled optics, physics, and interaction library, while Harbor's UI surface quality lagged behind due to circular corners, muted dark fills, ungrouped adjacent controls, hard-clipped scroll edges, and lack of tactile visual response.

Meanwhile, [ADR 0130](./0130-widget-runtime-driven-animation-api.md) established runtime-driven declarative animations (`SpringSpec`, `Curve`, `ControlFlowEffect::Poll`/`Wait`, `reduced_motion` snapping) while explicitly deferring scene-level 2D `Transform` and offscreen foreground capture layers to a future architectural decision addressing `BackdropFilter` compositing.

Alternatives considered:

1. **Retain the static material subset and tune colors/borders only:** Cannot deliver continuous-curvature corners, multi-shape SDF melting (`GlassGroup`), progressive scroll blur, adaptive local luminance tone, interactive pointer glow, or tactile spring flex/lens/morph transitions.
2. **Embed a WebView or port upstream `src/capture/` DOM rasterization:** Unnecessary and contrary to Harbor's pure-Rust/wgpu footprint; Harbor already composites all in-window content natively in GPU framebuffers.
3. **Full native Rust/wgpu port of the optics, compositing, physics, and practical desktop controls (chosen):** Ports the complete upstream rendering, optics, and motion algorithms natively into `harbor-widget` while preserving Harbor's wgpu architecture, code-owned presets, accessibility invariants, and terminal sharpness guarantees.

## Decision

- **Full native optics & single-pass shader port in `harbor-widget`:** Replace the per-filter separable Gaussian blur/frost pipeline with a **13-tap diamond Mipmap blur pyramid** and an interpolable flat `GlassRecipe` system (`Regular`, `Clear`, `Lens`, `Knob`, `Thumb`, size-interpolated by shortest side) plus 3×4 `tone_matrix` and `tint_matrix` transforms. Upgrade the glass fragment shader to support Apple continuous-curvature corners (Squircle), depth-dependent blur (`blurAt`), dual-ray refraction (`inner`/`outer`) with `ovalization`, large-surface edge color bleed, vivid saturation/gain rim highlights, outward hairline rim, integrated inner shadow ring and soft drop shadow (with layout-neutral visual outset), and interactive pointer `glow`.
- **Multi-shape SDF melting and progressive edge blur:** Support up to 8 shapes per glass primitive with smooth-union `melt` and Clark-formula `soft` parameters (`GlassGroup`), plus a 5-band directional `ProgressiveBlur` primitive sampling the shared Mipmap pyramid.
- **Asynchronous local background luminance adaptation (`Auto Tone`):** For eligible small glass surfaces (`shortest side <= 88 dp`, `appearance == Auto`, untinted), read back lowest-mip luminance asynchronously via non-blocking ring-buffered staging buffers (never stalling frame submission) and smoothly transition `darkness` with hysteresis, exposing resolved `GlassTone` to descendant widgets.
- **Scene-level 2D visual `Transform` and lens foreground capture (`uContent`):** Extend `harbor-widget`'s scene/render pipeline (resolving [ADR 0130](./0130-widget-runtime-driven-animation-api.md)'s deferred compositing boundary) with:
  1. Layout-neutral visual 2D `Transform` (`scale_x`, `scale_y`, `translate`) that bypasses raster resampling when identity (`scale == 1.0`, zero resting text blur) and transforms both glass and foreground children together during `Flex` press/drag physics.
  2. Scoped foreground content capture (`uContent`) for lifted `Lens` controls so the lens shader can bend/magnify underlying labels and apply 7-tap chromatic edge fringe independently of the background behind the control.
- **Physics & desktop-calibrated interaction controls:** Extend `SpringSpec` with iOS `(response, damping_ratio)`, impulse velocity preservation, and rubber-band damping (`soft`/`band`), and build `Flex`, `Drift`, `Lens`, and `Morph` controllers (with desktop mouse attenuation at 50% of touch give and full `reduced_motion` snap-off). Deliver Harbor's practical control set (`GlassSurface`, `GlassButton`, `GlassToolbar`, `GlassTabBar`, `GlassSegmentedControl`, `GlassMenu`, `GlassContextMenu`, `GlassHighlight`) alongside the follow-up reusable primitives (`GlassSwitch`, `GlassSlider`, `GlassPad`, delivered in T0009) in `harbor-widget`.
- **Preserved boundaries:** Sample already-drawn in-window GPU content only (never port `src/capture/` or perform cross-window desktop capture); keep host Windows Acrylic ([ADR 0026](./0026-unified-window-backdrop-tint-chain.md)), code-level recipes with zero TOML shader knobs ([ADR 0070](./0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0121](./0121-application-appearance-presets-and-accessibility-fallbacks.md)), terminal palette isolation ([ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md)), and upstream MIT copyright/permission notices intact.

## Consequences

- `harbor-widget` gains a unified, reusable Liquid Glass rendering, compositing, and physics engine capable of driving both floating overlays and persistent application chrome.
- Adding 2D visual `Transform`, outset scissor expansion, and `uContent` capture increases `frame_encoder` and damage/cache complexity; static-frame caching and identity-transform fast paths remain mandatory so idle and terminal-heavy frames stay crisp and efficient.
- Foreground terminal glyphs, cursors, and resting UI text remain strictly unblurred and unwarped.
