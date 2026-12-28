# Full Native Liquid Glass Engine and Overlay-Only UI Redesign

**Source:** [Spec 0089](../../spec/0089-liquid-glass-engine-and-ui-redesign.md), [ADR 0146](../../adr/0146-full-native-liquid-glass-engine-and-compositing.md), [ADR 0147](../../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)
**Ticket folder:** `.grimoire/ticket/0089-liquid-glass-engine-and-ui-redesign/`

## Overview

Port the full iOS 27 QuartzCore-modeled Liquid Glass engine from `Glass-HQ/liquid-glass` natively into `harbor-widget` (shared Mipmap blur pyramid, interpolable `GlassRecipe`, Squircle corners, multi-shape `GlassGroup` SDF melting, `ProgressiveBlur`, async `Auto Tone`, layout-neutral 2D visual `Transform`, `uContent` lens capture with chromatic fringe, `Flex`/`Drift`/`Lens`/`Morph` physics, and reusable controls), and execute an **overlay-only** Liquid Glass UI redesign in `harbor-app-ui` (clean flat docked Tab Rail over host Acrylic, unified `Regular` Liquid Glass on `CompactFlyout`/`HiddenPopover`, hover-expanding Pane control islands, upgraded overlays/popups, and unified design tokens).

Hard invariants across the set:
- Pure Rust/wgpu sampling already-drawn in-window content only (no web DOM capture or cross-window desktop capture).
- Overlay-only Liquid Glass: docked `Expanded`/`Compact` Tab Rail remains clean flat chrome (`0` glass, `0` `ProgressiveBlur`, `0` backdrop VRAM).
- Zero-pass, zero-VRAM opaque solid fallback under `reduced_transparency`, `HighContrast`, and `wgpu::DeviceType::Cpu` (WARP).
- Immediate snap (`0` `Poll` frames) under `Theme.reduced_motion`; zero resampling blur on resting text or terminal glyphs.
- Code-owned presets only (no raw shader knobs in `config.toml`); retain upstream MIT notices.

## Delivery Surfaces

- **`crates/harbor-widget` (Renderer & Scene):** `renderer/backdrop.rs`, `renderer/backdrop.wgsl` (and progressive blur shader), `renderer/quad.rs`, `renderer/text_renderer.rs`, `scene/primitive.rs`, `scene.rs`, `runtime/frame_encoder.rs`, `runtime.rs`.
- **`crates/harbor-widget` (Glass Optics, Motion & Controls):** `glass/` (`optics`, `motion`), `animation.rs`, `widgets/` (`backdrop_filter.rs`, `glass_group`, `progressive_blur`, `glass_surface`, `glass_button`, `glass_toolbar`, `glass_tab_bar`, `glass_segmented`, `glass_menu`, `glass_highlight`, and follow-up `glass_switch`/`glass_slider`/`glass_pad`), `theme.rs`, `prelude.rs`, `lib.rs`.
- **`crates/harbor-app-ui` (Design System & Floating-Island UI):** `appearance.rs`, `appearance/design_system.rs`, `tab_rail.rs` + `tab_rail/*`, `workspace.rs` + `workspace/pane_overlays.rs`, `search_bar.rs`, `palette.rs`, `group_popup.rs`, `confirmation.rs`, `quick_save.rs`, `resume_overlay.rs`, `scratchpad.rs`, `notifications.rs`.
- **Verification & Profiling:** `crates/harbor-widget/examples/glass_gallery.rs` (permanent interactive `winit` widget sandbox for T0001–T0006 and T0009, declared in `crates/harbor-widget/Cargo.toml` with `required-features = ["winit"]`), `crates/harbor-widget/examples/glass_chrome_bench.rs`, `scripts/profiling/bench_liquid_glass.ps1`, `crates/harbor-widget/tests/quad_renderer/gpu/backdrop.rs`, `crates/harbor-app-ui/src/workspace/tests/*`.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Multi-shape melting and `ProgressiveBlur` extend the unified SDF glass shader and sample the shared Mipmap pyramid |
| T0001 | T0003 | Async `Auto Tone` reads lowest-mip luminance from the shared Mipmap pyramid and blends `GlassRecipe` vectors |
| T0001 | T0004 | Lens `uContent` refraction and chromatic fringe plug into the upgraded `glass.wgsl` pipeline and outset-aware `frame_encoder` |
| T0002, T0004 | T0005 | `Morph` drives multi-shape SDF `soft`/`melt` from T0002; `Flex`/`Lens` drive 2D visual `Transform` and `uContent` capture from T0004 |
| T0002, T0003, T0005 | T0006 | Reusable glass controls compose `GlassGroup`, `Auto Tone`, and `Flex`/`Drift`/`Lens`/`Morph` controllers |
| T0006 | T0007 | Unified overlay design system and floating rail overlays (`CompactFlyout`, `HiddenPopover`) build on `harbor-widget` glass optics/presets while keeping docked rail flat |
| T0007 | T0008 | Pane control islands and workspace overlays build on the rebalanced `GlassAppearance`, `design_system.rs` tokens, and WARP/opaque degradation wiring from T0007 |
| T0006 | T0009 | Follow-up `GlassSwitch`, `GlassSlider`, and `GlassPad` share the `Lens`/`Drift`/`Flex` widget conventions established in T0006 |
| T0007, T0008 | T0010 | Concurrent floating-overlay benchmark, full WARP/multi-DPI verification, and ADR lifecycle closure require both rail overlays and upgraded workspace overlays to be in place |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0002, T0003, T0004 | Concurrent edits to `backdrop.rs`, `backdrop.wgsl`, `primitive.rs`, `frame_encoder.rs`, and `examples/glass_gallery.rs` | Keep uniform layout and `Primitive` extensions cleanly partitioned (shape array vs. readback ring vs. `uContent`/transform) and register each ticket's `glass_gallery` showcase in an independent section/tab, or merge sequentially after T0001 |
| T0007, T0009 | Public re-exports in `crates/harbor-widget/src/widgets.rs`, `lib.rs`, and `prelude.rs` | Append distinct widget modules cleanly; `T0009` has no dependency on `harbor-app-ui` and can land independently |
| T0007, T0008 | Shared `crates/harbor-app-ui/src/appearance.rs` and `design_system.rs` | T0007 establishes canonical tokens and recipes first; T0008 only adds overlay-specific helpers if needed |

## Recommended Order

1. **T0001** — Shared Mipmap blur pyramid + full iOS 27 `GlassRecipe` & single-pass shader (foundation).
2. **T0002**, **T0003**, **T0004** — Parallel-capable engine extensions (coordinate on `backdrop.rs` / `frame_encoder.rs` interfaces).
3. **T0005** — Physics & motion controllers (`Flex`, `Drift`, `Lens`, `Morph`).
4. **T0006** — Priority reusable Liquid Glass control suite in `harbor-widget`.
5. **T0007** — Design system alignment, WARP/accessibility gate, clean flat docked Tab Rail, and unified floating rail overlays (`CompactFlyout` / `Hidden` button & `HiddenPopover`).
6. **T0008** — Pane control islands and full workspace overlay/popup redesign (can run **T0009** in parallel or afterward).
7. **T0010** — Concurrent floating-overlay benchmark against ADR 0147 soft budgets (`2.5 ms` / `64 MiB`), WARP GPU regression, multi-DPI visual audit, and ADR status closure.
8. **T0009** (parallel-ready after T0006) — Follow-up reusable `GlassSwitch`, `GlassSlider`, and `GlassPad` primitives.

## Verification Cadence

- **T0001–T0006, T0009 (`harbor-widget`):** Each ticket is verified independently via unit/runtime tests, WARP GPU tests (where applicable), and its own interactive showcase section in `cargo run -p harbor-widget --features winit --example glass_gallery` (which is kept permanently in the repository).
- **T0007, T0008 (`harbor-app-ui`):** Visual verification switches directly to the main Harbor application (`harbor-app`), paired with full `harbor-app-ui` tests, WARP `gpu::` regression, and `scripts/dev/check_quick.ps1`.
- **T0010 (Whole-Chrome Closure):** Runs the hardware GPU benchmark (`scripts/profiling/bench_liquid_glass.ps1`), full workspace WARP/multi-DPI (`1.0x`/`1.5x`/`2.0x`) visual audit, `check_quick.ps1`, `check_examples.py --include-readmes`, and ADR 0146/0147 closure.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-mipmap-pyramid-and-ios27-optics-shader.md](./T0001-mipmap-pyramid-and-ios27-optics-shader.md) | Shared 13-tap Mipmap blur pyramid, interpolable iOS 27 `GlassRecipe` + matrices, Squircle/dual-refraction/bleed/vivid-rim/shadow/glow shader, outset-aware caching, and permanent `glass_gallery` sandbox scaffold |
| T0002 | [T0002-glass-group-melting-and-progressive-blur.md](./T0002-glass-group-melting-and-progressive-blur.md) | Up-to-8-shape SDF melting (`GlassGroup`) and 5-band directional `ProgressiveBlur` over the shared pyramid |
| T0003 | [T0003-async-adaptive-luminance-auto-tone.md](./T0003-async-adaptive-luminance-auto-tone.md) | Non-blocking lowest-mip GPU luminance readback, hysteresis `Auto Tone`, 0.3s `darkness` blending, and descendant `GlassTone` context |
| T0004 | [T0004-visual-2d-transform-and-lens-content-capture.md](./T0004-visual-2d-transform-and-lens-content-capture.md) | Layout-neutral 2D visual `Transform` (identity fast path) and scoped `uContent` lens capture with 7-tap RGB chromatic fringe |
| T0005 | [T0005-spring-physics-and-glass-motion-controllers.md](./T0005-spring-physics-and-glass-motion-controllers.md) | iOS `SpringSpec` extensions and `Runtime`-driven `Flex`, `Drift`, `Lens`, and `Morph` motion controllers with `reduced_motion` support |
| T0006 | [T0006-reusable-liquid-glass-control-suite.md](./T0006-reusable-liquid-glass-control-suite.md) | Priority `view!`-compatible glass widgets (`GlassSurface`, `GlassButton`, `GlassToolbar`, `GlassTabBar`, `GlassSegmentedControl`, `GlassMenu`/`GlassContextMenu`, `GlassHighlight`) |
| T0007 | [T0007-design-system-and-floating-island-tab-rail.md](./T0007-design-system-and-floating-island-tab-rail.md) | Unified overlay design tokens, WARP/accessibility fallback wiring, clean flat docked Tab Rail (`0` glass/VRAM), and cohesive `Regular` glass on floating rail overlays (`CompactFlyout`/`HiddenPopover`) |
| T0008 | [T0008-pane-control-islands-and-workspace-overlays-redesign.md](./T0008-pane-control-islands-and-workspace-overlays-redesign.md) | Hover-expanding multi-pane `GlassGroup` control islands and unified Liquid Glass redesign across all Harbor floating overlays, popups, and menus |
| T0009 | [T0009-followup-glass-switch-slider-and-pad-primitives.md](./T0009-followup-glass-switch-slider-and-pad-primitives.md) | Follow-up reusable `GlassSwitch`, `GlassSlider`, and `GlassPad` widgets in `harbor-widget` |
| T0010 | [T0010-whole-chrome-benchmark-gpu-verification-and-adr-closure.md](./T0010-whole-chrome-benchmark-gpu-verification-and-adr-closure.md) | Updated concurrent floating-overlay benchmark (`2.5 ms` / `64 MiB` soft target), full WARP/multi-DPI/readability verification, and ADR 0146/0147 closure |
