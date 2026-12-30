# Whole-Chrome Liquid Glass Policy and Shared Pyramid Budget

**Status:** Active
**Date:** 2026-12-26 (Revised 2026-12-28: Overlay-Only Liquid Glass Policy)
**Supersedes:** [0129-whole-chrome-liquid-glass-gate-and-degradation-policy](./0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)
**Applies to:** `crates/harbor-widget/src/renderer/backdrop.rs`, `crates/harbor-widget/src/renderer/backdrop/`, `crates/harbor-app-ui/src/appearance.rs`, `crates/harbor-app-ui/src/tab_rail.rs`, `crates/harbor-widget/examples/glass_chrome_bench.rs`
**Enforced by:** `crates/harbor-app-ui/src/workspace/tests/tabs.rs`, `crates/harbor-app-ui/src/workspace/tests/theme_surfaces.rs`, `scripts/profiling/bench_liquid_glass.ps1`
**Revisit when:** `scripts/profiling/bench_liquid_glass.ps1` exceeds the 2.5 ms p95 / 64 MiB soft targets on hardware GPUs, or Harbor revisits applying in-window Liquid Glass to persistent docked chrome.
**Related:** [0026-unified-window-backdrop-tint-chain](./0026-unified-window-backdrop-tint-chain.md), [0070-shared-application-glass-presets-with-local-overrides](./0070-shared-application-glass-presets-with-local-overrides.md), [0121-application-appearance-presets-and-accessibility-fallbacks](./0121-application-appearance-presets-and-accessibility-fallbacks.md), [0146-full-native-liquid-glass-engine-and-compositing](./0146-full-native-liquid-glass-engine-and-compositing.md)
**Note (2026-12-30):** `BackdropRenderer` entry types and `prepare()` staging helpers were split across `crates/harbor-widget/src/renderer/backdrop/{entry,tests}.rs` and `crates/harbor-widget/src/runtime/frame_encoder/{damage,external_clip,text_resources}.rs` with unchanged overlay policy and shared pyramid budgets.

## Context

[ADR 0129](./0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md) prohibited applying native `BackdropFilter` passes to persistent application chrome because the legacy per-filter renderer allocated four crop textures and executed four blur/frost passes per glass region (`5.384 ms` median, `>= 181.21 MiB` VRAM for 7 chrome regions at `2560x1440@2.0x` on RX 7900 XT).

With [ADR 0146](./0146-full-native-liquid-glass-engine-and-compositing.md) replacing per-filter blur passes with a shared Mipmap blur pyramid, Harbor adopts iOS 27 Liquid Glass optics across **floating overlay layers** while revisiting whether persistent docked chrome should emit in-window glass passes.

> **2026-12-28 Revision:** User design refinement established an **overlay-only Liquid Glass boundary**. Persistent docked chrome (`Expanded` and `Compact` Tab Rail) sits directly over the host window backdrop (DWM Acrylic on Windows) as clean flat chrome with zero outer panel glass or progressive-blur passes, reserving native Liquid Glass for floating overlay layers (`CompactFlyout`, `Hidden` button & `HiddenPopover`, pane control islands, status pills, `SearchBar`, `CommandPalette`, popups, `Scratchpad`, `Notifications`, `Tooltip`, and context menus) plus the single docked selection capsule noted below. This supersedes the earlier draft wording in this ADR that proposed in-window glass on the docked Tab Rail panel itself.
>
> **2026-12-28 Correction:** Clarified in place that both `Expanded` and `Compact` docked Tab Rails emit at most `1` `12 dp` `GlassVariant::Clear` sliding selection capsule (`GlassHighlight`) for the active tab or collapsed active group header (suppressed with `0` extra `Poll` frames while `CompactFlyout` is mounted), while keeping the docked rail surface flat with `0` outer panel glass and `0` `Primitive::ProgressiveBlur`.

Alternatives considered:

1. **Whole-chrome Liquid Glass including persistent docked Tab Rail:** Applies in-window glass to the docked rail as a floating side island, but causes unnecessary persistent offscreen passes and visual clutter behind static docked chrome.
2. **Unbounded overlay glass without performance tracking:** Risks silent regressions in VRAM or frame time on multi-pane high-DPI setups with concurrent overlays.
3. **Overlay-only Liquid Glass backed by a shared Mipmap pyramid with revised soft observation budgets and mandatory safety fallbacks (chosen):** Keeps persistent docked chrome clean, zero-pass, and directly over host Acrylic while delivering unified iOS 27 Liquid Glass across all floating overlay surfaces.

## Decision

- **Overlay-only Liquid Glass boundary:** Native in-window Liquid Glass (`Primitive::Glass`, `GlassGroup`, `ProgressiveBlur`, `GlassHighlight` glass) is reserved for **floating overlay layers** rendered above workspace/terminal content, plus the single docked selection capsule below:
  - **Docked Tab Rail keeps a flat chrome surface:** `Expanded` and `Compact` docked Tab Rail emit `0` outer panel `Primitive::Glass`, `0` `Primitive::Backdrop`, and `0` `Primitive::ProgressiveBlur` (no `6 dp` floating-island gap; action buttons stay anchored at the bottom), sitting directly over Windows host DWM Acrylic ([ADR 0026](./0026-unified-window-backdrop-tint-chain.md)). In translucent hardware-GPU mode, the docked rail (`Expanded` and `Compact`) emits at most `1` `12 dp` `GlassVariant::Clear` sliding `GlassHighlight` selection capsule for the active tab or collapsed active group header, and suppresses it (`0` docked glass primitives, `0` extra `Poll` frames) whenever `CompactFlyout` is mounted above it.
  - **Floating Rail Overlays (`CompactFlyout`, `Hidden` button & `HiddenPopover`):** Render with the unified iOS 27 `Regular` Liquid Glass optical recipe (`GlassSpec::regular(is_dark)`, transparent `panel_fill`, zero `panel_border`, `12 dp` Squircle radius), using a non-glass `12 dp` translucent sliding selection capsule inside the panel so there is no nested glass (`1` outer glass primitive total).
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

- Persistent docked workspace chrome stays clean and lightweight directly over host Acrylic (emitting at most one `12 dp` `Clear` selection capsule when translucent, suppressed under `CompactFlyout`) while every floating overlay shares cohesive iOS 27 Liquid Glass optics on hardware GPUs.
- Concurrent floating-overlay rendering efficiency depends on the shared Mipmap pyramid and accurate damage/cache invalidation in `BackdropRenderer` and `frame_encoder`.
- `crates/harbor-widget/examples/glass_chrome_bench.rs` and `scripts/profiling/bench_liquid_glass.ps1` remain the repeatable regression gate for the revised `2.5 ms` / `64 MiB` target budgets (and verify the `opaque_baseline` allocates `0` backdrop VRAM).

## Verification Evidence

Measured via `pwsh -NoProfile -File scripts/profiling/bench_liquid_glass.ps1` (commit `6f7b0763` + benchmark/MIT updates on 2026-12-28) across discrete hardware (**AMD Radeon RX 7900 XT**, DX12, driver `32.0.32031.5009`) and **WARP** (`Microsoft Basic Render Driver`, DX12 CPU):

- **Docked Rail / Opaque Baseline (`opaque_baseline`):** `0` glass passes and `0.00 MiB` offscreen backdrop VRAM across all viewports (`1280x800@1.0x`, `1920x1080@1.5x`, `2560x1440@2.0x`) on both hardware GPU and WARP.
- **RX 7900 XT, `1280x800@1.0x`, live:** `opaque_baseline` `0.471 ms` med / `0.749 ms` p95 (`0.00 MiB`); `overlay_single` `0.883 ms` med / `1.116 ms` p95 (`2.00 MiB`); `overlay_dual` `1.083 ms` med / `1.379 ms` p95 (`2.00 MiB`); `floating_overlays_sim` (6 passes: floating rail overlay, two `GlassGroup` pane islands, Command Palette with `ProgressiveBlur`, Notification) `2.091 ms` med / `2.558 ms` p95 (`+1.808 ms` p95 over opaque, `2.00 MiB`).
- **RX 7900 XT, `1920x1080@1.5x`, live:** `opaque_baseline` `0.988 ms` med / `1.043 ms` p95 (`0.00 MiB`); `overlay_single` `1.390 ms` med / `1.614 ms` p95 (`4.00 MiB`); `overlay_dual` `1.226 ms` med / `1.857 ms` p95 (`4.00 MiB`); `floating_overlays_sim` `2.334 ms` med / `3.730 ms` p95 (`+2.687 ms` p95 over opaque, `4.00 MiB`).
- **RX 7900 XT, `2560x1440@2.0x` (5K physical), live (ADR 0147 target viewport):** `opaque_baseline` `0.721 ms` med / `1.024 ms` p95 (`0.00 MiB`); `overlay_single` `1.226 ms` med / `1.492 ms` p95 (`6.67 MiB`); `overlay_dual` `1.446 ms` med / `2.033 ms` p95 (`6.67 MiB`); `floating_overlays_sim` `2.564 ms` med / `3.304 ms` p95 (`+2.280 ms` p95 over opaque <= `2.5 ms` target; `6.67 MiB` live / `15.41 MiB` static cached <= `64 MiB` target, down from `>= 181.21 MiB` under the legacy renderer).
- **WARP CPU rasterizer, `1280x800@1.0x`, live:** `opaque_baseline` `4.804 ms` med / `5.058 ms` p95; `overlay_single` `14.389 ms` med; `overlay_dual` `19.592 ms` med; `floating_overlays_sim` `43.627 ms` med / `44.768 ms` p95 (`+39.710 ms` p95), confirming the necessity of mandatory opaque fallback on `wgpu::DeviceType::Cpu`.
- **Automated & manual verification:** Full WARP `gpu::` suite (`HARBOR_TEST_GPU=dx12-warp`, `test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`), `check_examples.py --include-readmes` (`45 passed`), `cargo check --locked -p harbor-widget --features winit --example glass_gallery`, `check_quick.ps1`, and user-verified visual/multi-DPI (`1.0x`/`1.5x`/`2.0x`), Dark/Light/HighContrast/Reduced Transparency/Reduced Motion, active/inactive window, and terminal text sharpness inspection all passed.
