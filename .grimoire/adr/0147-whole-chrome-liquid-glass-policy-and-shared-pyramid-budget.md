# Whole-Chrome Liquid Glass Policy and Shared Pyramid Budget

**Status:** Proposed
**Date:** 2026-12-26
**Supersedes:** [0129-whole-chrome-liquid-glass-gate-and-degradation-policy](./0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)
**Related:** [0026-unified-window-backdrop-tint-chain](./0026-unified-window-backdrop-tint-chain.md), [0070-shared-application-glass-presets-with-local-overrides](./0070-shared-application-glass-presets-with-local-overrides.md), [0121-application-appearance-presets-and-accessibility-fallbacks](./0121-application-appearance-presets-and-accessibility-fallbacks.md), [0146-full-native-liquid-glass-engine-and-compositing](./0146-full-native-liquid-glass-engine-and-compositing.md)

## Context

[ADR 0129](./0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md) prohibited applying native `BackdropFilter` passes to persistent application chrome because the legacy per-filter renderer allocated four crop textures and executed four blur/frost passes per glass region (`5.384 ms` median, `>= 181.21 MiB` VRAM for 7 chrome regions at `2560x1440@2.0x` on RX 7900 XT). That restriction kept the docked Tab Rail and pane chrome on flat translucent tokens over DWM Acrylic, creating a visible visual-quality gap between persistent chrome and floating glass overlays.

With [ADR 0146](./0146-full-native-liquid-glass-engine-and-compositing.md) replacing per-filter blur passes with a shared Mipmap blur pyramid and introducing a coordinated UI visual and layout redesign, Harbor prioritizes cohesive whole-chrome Liquid Glass presentation on hardware GPUs while retaining strict accessibility and software-renderer safety fallbacks.

Alternatives considered:

1. **Keep persistent chrome excluded from Liquid Glass:** Preserves minimal baseline GPU overhead but leaves the main workspace chrome visually disjointed from floating overlays.
2. **Unbounded whole-chrome glass without performance tracking:** Risks silent regressions in VRAM or frame time on multi-pane high-DPI setups.
3. **Enable whole-chrome Liquid Glass backed by a shared Mipmap pyramid with revised soft observation budgets and mandatory safety fallbacks (chosen):** Delivers unified desktop visual quality across docked chrome and overlays while keeping degradation rules explicit and measurable.

## Decision

- **Lift the whole-chrome Liquid Glass prohibition:** Enable native Liquid Glass across persistent application chrome as well as transient floating overlays, paired with a cohesive floating-island UI layout:
  - **Floating Liquid Side Island Tab Rail:** Preserve `Expanded`, `Compact` (+ `CompactFlyout`), and `Hidden` (+ `HiddenPopover`) presentation modes, shortcuts, and drag-and-drop semantics, while styling the docked rail as a side-by-side padded floating Squircle glass island beside an unobstructed terminal canvas, with a `GlassGroup` action cluster, `ProgressiveBlur` scroll edges, and a glass/lens active-tab indicator.
  - **Unified Pane Control Islands & Overlays:** Upgrade multi-pane top controls into hover-expanding `GlassGroup` control islands (compact resting indicator, unobstructed terminal vertical space), and unify Search Bar, Command Palette, Menus, Popups, Scratchpad, Notifications, Broadcast/Maximized pills, and Tooltips under the shared iOS 27 optical recipes, `Morph` transitions, `GlassHighlight`, and refined typography/spacing tokens.
- **Shared Mipmap blur pyramid + revised soft target budgets:** Back whole-chrome glass with a shared Mipmap blur pyramid and static-region caching rather than per-region 4-pass separable blur crops. Replace ADR 0129's hard `<= 1.0 ms` / `<= 32 MiB` block with hardware-GPU **soft target observation budgets** measured via `scripts/profiling/bench_liquid_glass.ps1` at `2560x1440@2.0x` live:
  - Target added p95 GPU frame time `<= 2.5 ms` over `opaque_baseline`,
  - Target total offscreen backdrop VRAM `<= 64 MiB`.
  Exceeding soft targets triggers optimization investigation and documented evidence rather than disabling hardware-GPU whole-chrome glass by policy.
- **Mandatory degradation and readability invariants (unchanged):**
  - **Accessibility (`reduced_transparency` / `HighContrast`):** Must degrade to opaque solid surfaces with crisp borders and focus rings, emitting `0` glass backdrop passes and `0` offscreen backdrop VRAM.
  - **Software / CPU rendering (`wgpu::DeviceType::Cpu` / WARP):** Must degrade to opaque solid fallback surfaces by default rather than running multi-region GPU glass shaders on CPU rasterizers.
  - **Reduced motion (`reduced_motion`):** Disables spring flex/drift/morph/lens animations and pointer glow motion, snapping immediately with `0` `Poll` frames.
  - **Inactive windows:** Rely on cached static glass/inactive styling without unnecessary live re-blurring.
  - **Terminal sharpness invariant:** Foreground terminal glyphs, cursors, and resting UI labels must never pass through backdrop blur or displacement.
- **Configuration boundary preserved:** `[appearance]` in `config.toml` continues exposing only presets (`system`, `dark`, `light`, `high-contrast`) and accessibility overrides (`reduced_transparency`, `reduced_motion`), never raw shader parameters ([ADR 0070](./0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0121](./0121-application-appearance-presets-and-accessibility-fallbacks.md)).

## Consequences

- Harbor achieves uniform Liquid Glass aesthetics across persistent chrome (floating side island Tab Rail, pane control islands) and transient overlays on hardware GPUs.
- Whole-chrome rendering efficiency depends on the shared Mipmap pyramid and accurate damage/cache invalidation in `BackdropRenderer` and `frame_encoder`.
- `crates/harbor-widget/examples/glass_chrome_bench.rs` and `scripts/profiling/bench_liquid_glass.ps1` remain the repeatable regression gate for the revised `2.5 ms` / `64 MiB` target budgets.
