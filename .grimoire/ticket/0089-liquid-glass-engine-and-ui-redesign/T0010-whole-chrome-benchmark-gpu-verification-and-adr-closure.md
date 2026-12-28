# Floating-Overlay Benchmark, Full GPU/DPI Verification, and ADR Closure

**Ticket ID:** T0010
**Source:** [Spec 0089](../../spec/0089-liquid-glass-engine-and-ui-redesign.md) (R7.1–R7.3), [ADR 0146](../../adr/0146-full-native-liquid-glass-engine-and-compositing.md), [ADR 0147](../../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)
**Status:** Done

## Goal

Update Harbor's Liquid Glass benchmark to measure concurrent floating overlays (multi-pane control islands, floating rail overlays, `ProgressiveBlur`, and active overlays) on discrete hardware against [ADR 0147](../../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)'s soft target budgets (`<= 2.5 ms` p95 added GPU frame time and `<= 64 MiB` total offscreen backdrop VRAM at `2560x1440@2.0x`), verify docked Tab Rail emits `0` glass passes and `0` backdrop VRAM at rest, run full WARP GPU regression, multi-DPI/readability/degradation audits, and advance [ADR 0146](../../adr/0146-full-native-liquid-glass-engine-and-compositing.md) and [ADR 0147](../../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md) to `Completed`.

## Affected Surfaces

- `crates/harbor-widget/examples/glass_chrome_bench.rs` & `scripts/profiling/bench_liquid_glass.ps1` (update benchmark scenarios to reflect the shared Mipmap pyramid, clean flat docked rail at `0` VRAM, floating rail/pane control overlays, `ProgressiveBlur`, and active popups)
- `crates/harbor-widget/tests/quad_renderer/gpu/backdrop.rs` & `crates/harbor-app-ui/src/workspace/tests/palette_render/gpu.rs`
- `.grimoire/adr/0146-full-native-liquid-glass-engine-and-compositing.md` & `.grimoire/adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md` (status `Proposed` → `Completed`, with measured hardware evidence)
- `.grimoire/spec/0089-liquid-glass-engine-and-ui-redesign.md` (status updated upon verified delivery)

## Approach

- Update `glass_chrome_bench.rs` so scenarios measure `opaque_baseline`, `overlay_single`, `overlay_dual`, and concurrent `floating_overlays_sim` across `1280x800@1.0x`, `1920x1080@1.5x`, and `2560x1440@2.0x` (live background) plus docked-rail resting `0`-pass/`0`-VRAM and WARP opaque-fallback verification.
- Execute `scripts/profiling/bench_liquid_glass.ps1` on hardware GPU and verify whether p95 added GPU time `<= 2.5 ms` and total offscreen backdrop VRAM `<= 64 MiB`; if exceeded, profile and optimize pyramid sharing/caching or document the evidence and follow-up optimization triggers per ADR 0147.
- Run the full WARP GPU test suite, `scripts/dev/check_quick.ps1`, `scripts/docs/check_examples.py --include-readmes` (for public `harbor-widget` API additions), and confirm the permanently retained `crates/harbor-widget/examples/glass_gallery.rs` still builds cleanly with `--features winit`.
- Perform manual visual inspection across `1.0x`, `1.5x`, `2.0x` DPI, Dark/Light/HighContrast/Reduced Transparency/Reduced Motion, active/inactive window states, and terminal text sharpness.

## Dependencies and Coordination

- **Blocked by:** T0007, T0008 (clean docked rail + floating rail overlays, pane control islands, and overlays must all be implemented before end-to-end benchmarking and ADR closure).
- **Blocks:** None.
- **Coordination risks:** T0009 (follow-up `GlassSwitch`/`GlassSlider`/`GlassPad`) is not a blocker for whole-chrome workspace verification or ADR 0147 closure; note its status accurately when closing ADR 0146.

## Acceptance

- [x] `scripts/profiling/bench_liquid_glass.ps1` runs cleanly on discrete GPU and records median/p95 GPU frame time and offscreen backdrop VRAM across `1.0x`, `1.5x`, and `2.0x` against ADR 0147's `<= 2.5 ms` p95 / `<= 64 MiB` soft targets (with any overrun investigated and documented).
- [x] `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1` passes completely.
- [x] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` and `python scripts/docs/check_examples.py --include-readmes` pass cleanly, and the permanently retained `crates/harbor-widget/examples/glass_gallery.rs` builds cleanly (`cargo check -p harbor-widget --features winit --example glass_gallery`).
- [x] Visual/DPI (`1.0x`/`1.5x`/`2.0x`), Dark/Light/HighContrast/Reduced Transparency/Reduced Motion, inactive-window, and terminal-sharpness checks are verified and recorded.
- [x] Upstream `Glass-HQ/liquid-glass` MIT attribution notices are verified on all adapted files, and ADR 0146 / ADR 0147 metadata is updated accurately.

## Out of Scope

- Implementing new product features beyond bug fixes or performance optimizations uncovered by verification.
