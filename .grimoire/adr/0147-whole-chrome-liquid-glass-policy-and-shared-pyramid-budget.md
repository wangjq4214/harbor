# Whole-Chrome Liquid Glass Policy and Shared Pyramid Budget

**Status:** Proposed (Revised 2026-12-28: Overlay-Only Liquid Glass Policy)
**Date:** 2026-12-26
**Supersedes:** [0129-whole-chrome-liquid-glass-gate-and-degradation-policy](./0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)
**Related:** [0026-unified-window-backdrop-tint-chain](./0026-unified-window-backdrop-tint-chain.md), [0070-shared-application-glass-presets-with-local-overrides](./0070-shared-application-glass-presets-with-local-overrides.md), [0121-application-appearance-presets-and-accessibility-fallbacks](./0121-application-appearance-presets-and-accessibility-fallbacks.md), [0146-full-native-liquid-glass-engine-and-compositing](./0146-full-native-liquid-glass-engine-and-compositing.md)

## Context

[ADR 0129](./0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md) prohibited applying native `BackdropFilter` passes to persistent application chrome because the legacy per-filter renderer allocated four crop textures and executed four blur/frost passes per glass region (`5.384 ms` median, `>= 181.21 MiB` VRAM for 7 chrome regions at `2560x1440@2.0x` on RX 7900 XT).

With [ADR 0146](./0146-full-native-liquid-glass-engine-and-compositing.md) replacing per-filter blur passes with a shared Mipmap blur pyramid, Harbor adopts iOS 27 Liquid Glass optics across **floating overlay layers** while revisiting whether persistent docked chrome should emit in-window glass passes.

> **2026-12-28 Revision:** User design refinement established an **overlay-only Liquid Glass boundary**. Persistent docked chrome (`Expanded` and `Compact` Tab Rail) sits directly over the host window backdrop (DWM Acrylic on Windows) as clean flat chrome with zero in-window glass or progressive-blur passes, reserving native Liquid Glass strictly for layers that float above content (`CompactFlyout`, `Hidden` button & `HiddenPopover`, pane control islands, status pills, `SearchBar`, `CommandPalette`, popups, `Scratchpad`, `Notifications`, `Tooltip`, and context menus). This supersedes the earlier draft wording in this ADR that proposed in-window glass on the docked Tab Rail.

Alternatives considered:

1. **Whole-chrome Liquid Glass including persistent docked Tab Rail:** Applies in-window glass to the docked rail as a floating side island, but causes unnecessary persistent offscreen passes and visual clutter behind static docked chrome.
2. **Unbounded overlay glass without performance tracking:** Risks silent regressions in VRAM or frame time on multi-pane high-DPI setups with concurrent overlays.
3. **Overlay-only Liquid Glass backed by a shared Mipmap pyramid with revised soft observation budgets and mandatory safety fallbacks (chosen):** Keeps persistent docked chrome clean, zero-pass, and directly over host Acrylic while delivering unified iOS 27 Liquid Glass across all floating overlay surfaces.

## Decision

- **Overlay-only Liquid Glass boundary:** Native in-window Liquid Glass (`Primitive::Glass`, `GlassGroup`, `ProgressiveBlur`, `GlassHighlight` glass) is strictly restricted to **floating overlay layers** rendered above workspace/terminal content:
  - **Docked Tab Rail remains clean flat chrome:** `Expanded` and `Compact` docked Tab Rail emit `0` in-window `Primitive::Glass`, `0` `Primitive::Backdrop`, `0` `Primitive::ProgressiveBlur`, and `0` offscreen backdrop VRAM (no `6 dp` floating-island gap; action buttons stay anchored at the bottom), sitting directly over Windows host DWM Acrylic ([ADR 0026](./0026-unified-window-backdrop-tint-chain.md)).
  - **Floating Rail Overlays (`CompactFlyout`, `Hidden` button & `HiddenPopover`):** Render with the unified iOS 27 `Regular` Liquid Glass optical recipe (`GlassSpec::regular(is_dark)`, transparent `panel_fill`, zero `panel_border`, `12 dp` Squircle radius).
  - **Unified Pane Control Islands & Floating Overlays:** Multi-pane hover-expanding control islands, Broadcast/Maximized pills, `SearchBar`, `CommandPalette`, `GroupPopup`, `ProfileChooser`, `Confirmation`, `QuickSave`, `Resume`, `Scratchpad` (expanded portal and minimized corner pill), `Notifications`, `Tooltip`, and context menus all use the shared iOS 27 optical recipes, `GlassGroup` clusters, `ProgressiveBlur`, `GlassHighlight`, and `Morph` transitions.
- **Shared Mipmap blur pyramid + revised soft target budgets:** Back floating overlay glass with a shared Mipmap blur pyramid and static-region caching rather than per-region 4-pass separable blur crops. Replace ADR 0129's hard `<= 1.0 ms` / `<= 32 MiB` gate with hardware-GPU **soft target observation budgets** measured across concurrent floating overlays via `scripts/profiling/bench_liquid_glass.ps1` at `2560x1440@2.0x` live:
  - Target added p95 GPU frame time `<= 2.5 ms` over `opaque_baseline`,
  - Target total offscreen backdrop VRAM `<= 64 MiB`.
  Exceeding soft targets triggers optimization investigation and documented evidence rather than disabling hardware-GPU overlay glass by policy.
- **Mandatory degradation and readability invariants (unchanged):**
  - **Accessibility (`reduced_transparency` / `HighContrast`):** Must degrade all floating overlays to opaque solid surfaces with crisp borders and focus rings, emitting `0` glass/backdrop/progressive-blur passes and `0` offscreen backdrop VRAM.
  - **Software / CPU rendering (`wgpu::DeviceType::Cpu` / WARP):** Must degrade all floating overlays to opaque solid fallback surfaces by default rather than running GPU glass shaders on CPU rasterizers.
  - **Reduced motion (`reduced_motion`):** Disables spring flex/drift/morph/lens animations and pointer glow motion, snapping immediately with `0` `Poll` frames.
  - **Inactive windows:** Rely on cached static glass/inactive styling without unnecessary live re-blurring.
  - **Terminal sharpness invariant:** Foreground terminal glyphs, cursors, and resting UI labels must never pass through backdrop blur or displacement.
- **Configuration boundary preserved:** `[appearance]` in `config.toml` continues exposing only presets (`system`, `dark`, `light`, `high-contrast`) and accessibility overrides (`reduced_transparency`, `reduced_motion`), never raw shader parameters ([ADR 0070](./0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0121](./0121-application-appearance-presets-and-accessibility-fallbacks.md)).

## Consequences

- Persistent docked workspace chrome stays clean, lightweight, and zero-VRAM over host Acrylic while every floating overlay shares cohesive iOS 27 Liquid Glass optics on hardware GPUs.
- Concurrent floating-overlay rendering efficiency depends on the shared Mipmap pyramid and accurate damage/cache invalidation in `BackdropRenderer` and `frame_encoder`.
- `crates/harbor-widget/examples/glass_chrome_bench.rs` and `scripts/profiling/bench_liquid_glass.ps1` remain the repeatable regression gate for the revised `2.5 ms` / `64 MiB` target budgets (and verify docked rail at rest allocates `0` backdrop VRAM).
