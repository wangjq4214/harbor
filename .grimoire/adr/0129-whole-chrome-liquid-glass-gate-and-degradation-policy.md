# Whole-Chrome Liquid-Glass Gate and Degradation Policy

**Status:** Superseded
**Date:** 2026-12-21
**Superseded by:** [0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget](./0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)
**Applies to:** `crates/harbor-widget/src/renderer/backdrop.rs`, `crates/harbor-app-ui/src/appearance.rs`, `crates/harbor-widget/examples/glass_chrome_bench.rs`
**Enforced by:** `crates/harbor-app-ui/src/workspace/tests/theme_surfaces.rs`, `scripts/profiling/bench_liquid_glass.ps1`
**Revisit when:** BackdropRenderer adopts a shared downsampled blur pyramid meeting <=1.0 ms p95 and <=32 MiB VRAM at 2560x1440@2.0x in bench_liquid_glass.ps1.
**Related:** [ADR 0070](./0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0076](./0076-native-liquid-glass-material-port.md), [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md), [Issue #248](https://github.com/wangjq4214/harbor/issues/248).
**Evidence (local verification record, gitignored):** `docs/verification/0248-whole-chrome-liquid-glass-gate.md` (key numbers summarized below).

## Context

GitHub Issue [#248](https://github.com/wangjq4214/harbor/issues/248) (`[N14]`) asks whether Harbor's native `BackdropFilter` / `BackdropMaterial` liquid-glass primitive ([ADR 0076](./0076-native-liquid-glass-material-port.md)) should expand from transient floating overlays (search bar, command palette, notifications, confirmation overlay, quick save, broadcast pill) onto persistent application chrome such as the top tab rail, bottom status bar, and multi-pane headers/dividers.

Code inspection of `crates/harbor-widget/src/renderer/backdrop.rs` establishes the structural cost of every enabled `BackdropFilter` node:

- When `0` filters are active, `BackdropRenderer::frame` is `None` (`0` offscreen textures, `0` extra passes).
- When `≥ 1` filters are active, the renderer allocates `1` full-viewport offscreen render target (`physical_w × physical_h × 4` B for `Bgra8Unorm`), plus **per filter**: `1` `snapshot` texture, `1` `horizontal` blur texture, and (with Harbor's default frost material `fill_sigma = 21.8, fill_mix = -0.25`) `2` frost textures (`fill_h`, `fill_v`) — i.e., `4 × crop_w × crop_h × 4` B per filter, plus `1` `copy_texture_to_texture` and `4` render passes per filter per frame.

A standalone reproducible benchmark (`crates/harbor-widget/examples/glass_chrome_bench.rs`, wrapped by `scripts/profiling/bench_liquid_glass.ps1`) measured these scenarios on both a discrete GPU (**AMD Radeon RX 7900 XT**, DX12, driver `32.0.32031.5009`) and **WARP** (`Microsoft Basic Render Driver`, DX12 CPU):

- **RX 7900 XT, `1280x800@1.0x`, live terminal-like background:** `opaque_baseline` `0.436 ms` (`0.00 MiB`), `overlay_single` `1.015 ms` (`+132.6%`, `8.89 MiB`), `overlay_dual` `1.195 ms` (`+174.0%`, `10.39 MiB`), `whole_chrome_sim` (7 filters) `2.499 ms` (`+473.0%`, `22.65 MiB`).
- **RX 7900 XT, `1920x1080@1.5x`, live:** `opaque_baseline` `0.486 ms`, `overlay_single` `1.266 ms` (`+160.4%`, `29.01 MiB`), `overlay_dual` `1.920 ms` (`+294.8%`, `32.38 MiB`), `whole_chrome_sim` `3.761 ms` (`+673.3%`, p95 `4.942 ms`, `74.03 MiB`).
- **RX 7900 XT, `2560x1440@2.0x` (5K physical), live:** `opaque_baseline` `0.669 ms`, `overlay_single` `1.769 ms` (`+164.6%`, `76.19 MiB`), `overlay_dual` `2.062 ms` (`+208.4%`, `82.18 MiB`), `whole_chrome_sim` `5.384 ms` (`+705.3%`, p95 `5.767 ms`, max `6.285 ms`, `>= 181.21 MiB`).
- **WARP CPU rasterizer, `1280x800@1.0x`, live:** `opaque_baseline` `4.914 ms`, `overlay_single` `86.848 ms` (`+1667.3%`), `overlay_dual` `111.982 ms` (`+2178.8%`), `whole_chrome_sim` `345.781 ms` (`+6936.5%`, ~2.9 FPS).

Estimated VRAM figures above are conservative lower bounds using `pad = ceil(3 * 21.8)` dp; `BackdropRenderer` actually adds `refraction.displacement()` (`10.0` dp) before multiplying by `scale_factor`.

## Decision

1. **NO-GO on whole-chrome `BackdropFilter` expansion.** Do not apply per-region native liquid-glass `BackdropFilter` passes to persistent application chrome (tab rail, status bar, pane headers, dividers, or whole-window borders). On a flagship discrete GPU at 5K physical resolution, 7 glass chrome regions consume `5.384 ms` median (`5.767 ms` p95) and `>= 181.21 MiB` of offscreen VRAM before terminal text/image rendering or OS composition — leaving inadequate margin for integrated GPUs, 120/144 Hz displays, or multi-window sessions.
2. **Retain native liquid glass for transient floating overlays only.** Keep `BackdropFilter` / `GlassAppearance` scoped to transient overlays (`search_bar`, `palette`, `notifications`, `confirmation`, `quick_save`, `broadcast_pill`), where at most 1–2 filters are active simultaneously. Persistent chrome continues using the host DWM Acrylic backdrop (when available) and solid/translucent design tokens.
3. **Mandatory degradation policy:**
   - **Accessibility & explicit preference (`reduced_transparency` / `HighContrast`):** Must degrade to opaque solid surfaces (`opaque_surfaces()` in `crates/harbor-app-ui/src/appearance.rs`), emitting `0` `BackdropFilter` nodes and `0` offscreen backdrop texture bytes.
   - **Software / CPU rendering (`wgpu::DeviceType::Cpu` / WARP):** Because a single glass overlay takes `86.848 ms` (~11.5 FPS) on WARP at `1280x800@1.0x`, software-adapter deployments must prefer opaque solid fallback surfaces rather than multi-pass blur/frost refraction.
   - **Inactive windows & low-power conditions:** Persistent chrome relies on OS-managed inactive Acrylic styling (or opaque fallback) without running extra in-app `BackdropFilter` passes; transient overlays retain legible fills and borders even when backdrop blur is suppressed.
   - **Terminal text sharpness invariant:** Foreground terminal glyphs, cursor, and sharp UI text/controls over glass must never pass through backdrop displacement or blur.
4. **Revisit gate (thresholds required to reopen whole-chrome glass):** Any future proposal to expand `BackdropFilter` to persistent chrome must first optimize the renderer (e.g., single shared blurred/downsampled backdrop pyramid instead of 4 crop textures and 4 passes per filter) and re-run `scripts/profiling/bench_liquid_glass.ps1`, demonstrating:
   - `<= 1.0 ms` added p95 GPU frame time at `2560x1440@2.0x` live over `opaque_baseline` on discrete hardware,
   - `<= 32 MiB` total offscreen backdrop VRAM across the full chrome layout at `2560x1440@2.0x`, and
   - Verified cross-monitor DPI and human readability sign-off on both hardware and integrated GPUs.

## Alternatives Rejected

- **Shipping whole-chrome `BackdropFilter` immediately:** Unacceptable GPU frame-time (`+705.3%` at 5K live on RX 7900 XT) and VRAM (`>= 181.21 MiB`) overhead, severe regression on integrated/software GPUs, and unverified cross-monitor/visual acceptance.
- **Adding `harbor-widget` liquid-glass benchmarks to CI PR auto-comments:** Rejected because hosted `windows-latest` runners only provide WARP without a physical GPU or interactive DWM desktop; the benchmark stays local via `scripts/profiling/bench_liquid_glass.ps1`.

## Consequences

- Existing floating overlay glass behavior remains unchanged; no product UI regression or extra GPU cost is introduced.
- `crates/harbor-widget/examples/glass_chrome_bench.rs` and `scripts/profiling/bench_liquid_glass.ps1` provide a repeatable local gate for future backdrop-renderer optimizations.
- Physical cross-monitor DPI drag, subjective human visual readability, and integrated-GPU validation remain recorded as `NOT RUN` in `docs/verification/0248-whole-chrome-liquid-glass-gate.md` (local verification artifact).
