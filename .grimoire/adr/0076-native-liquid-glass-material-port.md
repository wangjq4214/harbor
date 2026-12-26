# Native Liquid Glass Material Port

**Status:** Superseded
**Date:** 2026-10-22
**Superseded by:** [0146-full-native-liquid-glass-engine-and-compositing](./0146-full-native-liquid-glass-engine-and-compositing.md)
**Applies to:** `crates/harbor-widget/src/renderer/backdrop.rs`, `crates/harbor-widget/src/widgets/backdrop_filter.rs`
**Enforced by:** `crates/harbor-widget/tests/backdrop_material.rs`, `crates/harbor-widget/tests/quad_renderer/gpu/backdrop.rs`
**Revisit when:** Liquid glass material switches away from native wgpu in-window BackdropFilter sampling.
**Related:** [ADR 0070](./0070-shared-application-glass-presets-with-local-overrides.md).

## Context

Translucent panel fills let underlying terminal text reduce legibility, while Harbor already had a widget-local backdrop sampler. Adapting [Glass-HQ/liquid-glass](https://github.com/Glass-HQ/liquid-glass/tree/a4331da89ee47bcaaef3276de522257f37b0ee26) (MIT license) directly into Rust/wgpu provides edge refraction, geometric rim highlights/side shading, and blur/tone processing without introducing React, a WebView, a browser SVG-filter engine, or upstream web animations.

## Decision

- Port only the material algorithms into `harbor-widget`'s native Rust/wgpu backdrop renderer (`BackdropFilter`), keeping generic sampling, refraction, and material composition in `harbor-widget` and shared `GlassAppearance` recipes/overrides in `harbor-app-ui` ([ADR 0070](./0070-shared-application-glass-presets-with-local-overrides.md)).
- Combine edge-local background displacement, outline-normal static highlights/side shading, and blur/tone processing while leaving foreground text and hit testing sharp and unaffected.
- Sample already-drawn in-window content only; do not replace the Windows host Acrylic backdrop or authorize desktop capture / cross-window refraction.
- Retain required upstream MIT copyright and permission notices on adapted portions.

## Consequences

- Search, command palette, notifications, and overlays share a native GPU liquid-glass material while keeping pure-Rust/wgpu footprint and existing blur-only/solid decoration compatibility.
