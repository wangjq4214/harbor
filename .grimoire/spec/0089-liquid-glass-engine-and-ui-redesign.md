# Full Native Liquid Glass Engine and Floating-Island UI Redesign

**Spec ID:** 0089
**Status:** Completed
**Date:** 2026-12-26
**Sources:** User `/grimoire-refine` request (full native port of `Glass-HQ/liquid-glass` + whole-chrome floating-island UI polish redesign), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md), [ADR 0146](../adr/0146-full-native-liquid-glass-engine-and-compositing.md), [ADR 0147](../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md).

## Requirements

### 1. Native iOS 27 Liquid Glass Optics & Shared Mipmap Blur Pyramid (`harbor-widget`)
- **R1.1 Shared Mipmap blur pyramid:** Replace per-filter four-pass separable blur/frost pipelines in `BackdropRenderer` with a shared 13-tap diamond Mipmap blur pyramid sampling already-drawn in-window GPU framebuffers, retaining damage-aware static output caching and zero-pass/zero-VRAM behavior when no glass primitives are active.
- **R1.2 Interpolable `GlassRecipe` & color matrices:** Provide flat, linearly interpolable `GlassRecipe` vectors implementing upstream iOS 27 measured optics for `Regular`, `Clear`, `Lens`, `Knob`, and `Thumb` materials, automatically interpolating small-control to large-panel parameters by shortest side (`64–160 dp`) and computing 3×4 `tone_matrix` and luminance-adaptive `tint_matrix` transforms.
- **R1.3 Single-pass optical fragment shader:** Upgrade the WGSL glass shader to render:
  - Apple continuous-curvature corners (Squircle) per corner radius,
  - Depth-dependent blur (`blurAt(distance)`) sampled via Mipmap LOD,
  - Dual-ray edge refraction (`inner` + `outer`) with center-leaning `ovalization`,
  - Large-surface edge color bleed (`bleed`) from outside the glass boundary,
  - Vivid saturation/gain directional top/bottom highlights (replacing additive-white-only wash), outward hairline side rim, integrated inner shadow ring, and soft drop shadow rendered from the unified SDF with layout-neutral visual outset,
  - Interactive pointer/touch `glow` (uniform lift + radial Gaussian spot),
  - Correct sRGB/linear and premultiplied-alpha handling across sRGB and non-sRGB targets.
- **R1.4 Outset-aware clipping & damage accounting:** Expanding visual bounds by `outset(recipe)` for drop shadow and outward rim must never alter widget layout geometry or hit-testing bounds, while `frame_encoder` damage intersection and cached outputs must include the outset region to prevent clipped shadows or stale trails.

### 2. Multi-Shape SDF Melting (`GlassGroup`) and Directional `ProgressiveBlur` (`harbor-widget`)
- **R2.1 Multi-shape SDF melting:** Support up to 8 rounded shapes per glass primitive with smooth-union `melt` and Clark-formula `soft` parameters. Provide a `GlassGroup` container widget that collects member glass bounds after layout and emits a single merged glass primitive so adjacent controls seamlessly melt together (including unified rim highlights and shadows).
- **R2.2 Directional `ProgressiveBlur`:** Provide a 5-band smooth progressive blur primitive and widget (`top`, `right`, `bottom`, `left` distances) sampling the shared Mipmap pyramid for scroll-edge transitions.

### 3. Asynchronous Local Background Luminance Adaptation (`Auto Tone`) (`harbor-widget`)
- **R3.1 Non-blocking GPU readback:** For eligible small untinted surfaces (`shortest side <= 88 dp`, `appearance == Auto`), read back average luminance (`luma`) from the lowest mip level via ring-buffered asynchronous staging buffers without blocking frame submission.
- **R3.2 Hysteresis & smooth tone transition:** Flip resolved `GlassTone` (`Light` / `Dark`) using hysteresis thresholds (`[0.1, 0.3]` when base scheme is light; `[0.7, 0.9]` when base scheme is dark), smoothly interpolate `darkness` over `0.3 s` to blend light/dark recipes, and expose resolved `GlassTone` to descendants so foreground labels and icons adapt automatically.

### 4. Scene 2D Visual `Transform`, Lens Foreground Capture (`uContent`), and Physics (`harbor-widget`)
- **R4.1 Layout-neutral 2D visual `Transform`:** Add visual `scale_x`, `scale_y`, and `translate` support across widget primitives (`Quad`, `Border`, `Icon`, `Text`, glass) so interactive controls deform glass and foreground content together without triggering relayout. Identity transforms (`scale == (1.0, 1.0)`, `translate == (0.0, 0.0)`) must execute a zero-resampling fast path so resting text and icons stay pixel-sharp.
- **R4.2 Scoped lens foreground capture (`uContent`) & chromatic fringe:** Provide a frame-encoder capture scope for lifted `Lens` controls that rasterizes underlying control labels/icons to a scratch texture (`uContent`) so the glass shader bends/magnifies foreground labels independently of the backdrop (`labelAmount`, `contentAmount`) and applies 7-tap RGB chromatic edge `fringe`.
- **R4.3 Physics & motion controllers:** Extend `SpringSpec` with iOS `(response, damping_ratio)`, impulse velocity preservation, and rubber-band damping (`soft`, `band`). Implement `Flex` (press expansion, drag lean/stretch, pointer glow, spring return with 50% mouse attenuation), `Drift` (velocity-coupled squash/stretch), `Lens` (rest-to-lifted recipe/geometry interpolation), and `Morph` (two-shape SDF liquid menu expansion/collapse with content cut). All motion must integrate with `Runtime::update(now)` (`Poll` → `Wait`) and snap immediately under `Theme.reduced_motion`.

### 5. Reusable Liquid Glass Control Suite (`harbor-widget`)
- **R5.1 Priority practical controls:** Provide `view!`-compatible reusable glass widgets covering Harbor's active interaction patterns: `GlassSurface` (optional `interactive` flex+glow), `GlassButton`, `GlassToolbar` (with `GlassGroup` melting and spacer splits), `GlassTabBar`, `GlassSegmentedControl`, `GlassMenu` / `GlassContextMenu` (press-drag-release selection, `Morph` liquid opening, in-place submenus), and `GlassHighlight` (pointer-following sliding capsule).
- **R5.2 Follow-up reusable primitives:** Defer `GlassSwitch`, `GlassSlider`, and `GlassPad` to follow-up tickets after the priority controls and UI redesign land (tracked in the same roadmap/slice plan, not dropped from the engine architecture).

### 6. Overlay-Only Liquid Glass UI Redesign (`harbor-app-ui`)
- **R6.1 Clean Docked Tab Rail & Unified Glass Floating Rail Overlays:** Preserve `Expanded`, `Compact` (+ `CompactFlyout`), and `Hidden` (+ `HiddenPopover`) presentation modes, keyboard shortcuts, focus policy, and tab/pane drag-and-drop semantics. Keep the docked rail (`Expanded` and `Compact`) as clean, flat chrome directly over the host window backdrop (`0` in-window `Primitive::Glass`, `0` `Primitive::Backdrop`, `0` `Primitive::ProgressiveBlur`, `0` offscreen backdrop VRAM, no `6 dp` floating-island gap, with action buttons anchored at the bottom), while styling floating rail overlays (`CompactFlyout`, `Hidden` floating button, and `HiddenPopover`) with the unified iOS 27 `Regular` Liquid Glass recipe (`GlassSpec::regular(is_dark)`, transparent `panel_fill`, zero `panel_border`, `12 dp` Squircle radius).
- **R6.2 Unified Pane Control Islands & Workspace Overlays:**
  - Redesign multi-pane top controls as a minimal resting glass indicator that expands smoothly on hover into a `GlassGroup` control island (without consuming permanent vertical terminal rows), visually aligned with Broadcast and Maximized glass pills.
  - Upgrade `SearchBar` (internal toggle cluster in `GlassGroup`), `CommandPalette` (clean iOS 27 optical recipe, `ProgressiveBlur` result list, `GlassHighlight` active/hover row capsule, elevated clear input well), `GroupPopup`, `ProfileChooser`, `Confirmation`, `QuickSave`, `Resume`, `Scratchpad` (floating window + corner pill), `Notifications`, `Tooltip`, and context menus (`Morph` liquid opening).
- **R6.3 Cohesive visual design tokens:** Rebalance `GlassAppearance` and `design_system.rs` across Dark and Light modes—replacing heavy muddy black overlay veils on floating overlays with optically balanced `Regular` / `Clear` / tinted glass recipes, unified Squircle corner radius ladder, refined padding/gap rhythm, and crisp typography/keycap hierarchy—while keeping all recipes code-owned (zero raw shader knobs in `config.toml`).

### 7. Performance, Degradation, Licensing & Policy Invariants
- **R7.1 Soft hardware GPU observation budgets:** Measure concurrent floating-overlay layouts via `scripts/profiling/bench_liquid_glass.ps1` (`crates/harbor-widget/examples/glass_chrome_bench.rs`) at `2560x1440@2.0x` live against soft targets of `<= 2.5 ms` p95 added GPU frame time over `opaque_baseline` and `<= 64 MiB` total offscreen backdrop VRAM ([ADR 0147](../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)), while verifying docked chrome at rest allocates `0` backdrop VRAM.
- **R7.2 Mandatory safety & accessibility fallbacks:** Under `reduced_transparency`, `HighContrast`, or `wgpu::DeviceType::Cpu` (WARP), all floating overlays and glass surfaces must degrade cleanly to opaque solid surfaces with crisp borders and focus rings, emitting `0` glass passes and `0` offscreen backdrop VRAM. Under `reduced_motion`, all spring/morph/lens/flex/glow animations snap immediately with `0` `Poll` frames.
- **R7.3 Unbreakable invariants & attribution:** Foreground terminal glyphs, cursors, and resting UI labels must never pass through blur or refraction; inactive windows rely on cached/low-power presentation; terminal `[colors]` remain decoupled from `[appearance]` ([ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md)); Windows host Acrylic coexistence remains intact ([ADR 0026](../adr/0026-unified-window-backdrop-tint-chain.md)); upstream `Glass-HQ/liquid-glass` MIT copyright and permission notices are retained on all adapted shader/optics/motion/control files.

## Solution

The implementation layers cleanly across `harbor-widget` (generic rendering, compositing, physics, and reusable controls) and `harbor-app-ui` (clean flat docked workspace chrome, overlay-only Liquid Glass surfaces, and unified design tokens):

1. **Optics & Pyramid Layer (`harbor-widget::glass::optics` + `renderer::backdrop`):**
   - Generate a shared 13-tap diamond Mipmap pyramid from the captured in-window framebuffer region (reused across overlapping/nearby glass surfaces within a paint-order segment and invalidated per crop damage).
   - Pack up to 8 shapes, `melt`/`soft`, `GlassRecipe`, 3×4 `u_face`/`u_bleed`/`u_tint` matrices, and outset bounds into uniform buffers consumed by the single-pass `glass.wgsl` shader and the 5-band `progressive_blur.wgsl` pass.
   - Maintain a small ring of staging buffers for asynchronous lowest-mip luma readback driving per-surface `Auto Tone` hysteresis and `darkness` interpolation.
2. **Compositing & Physics Layer (`harbor-widget::scene` + `runtime::frame_encoder` + `glass::motion`):**
   - Add scoped 2D visual `Transform` metadata on scene items (with identity fast path) and a `LensContentCapture` pass in `frame_encoder` to populate `uContent` before drawing a lifted lens over its control track.
   - Drive `Flex`, `Drift`, `Lens`, and `Morph` through `Runtime::update(now)` so animations automatically govern `ControlFlowEffect::Poll`/`Wait` and obey `Theme.reduced_motion`.
3. **Controls & Overlay-Only UI Layer (`harbor-widget::widgets` + `harbor-app-ui`):**
   - Build reusable `GlassGroup`, `ProgressiveBlur`, `GlassSurface`, `GlassButton`, `GlassToolbar`, `GlassTabBar`, `GlassSegmentedControl`, `GlassMenu`/`GlassContextMenu`, and `GlassHighlight` widgets using `view!`-compatible child contracts ([ADR 0080](../adr/0080-unify-child-cardinality-and-replacement-semantics.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)).
   - Refactor `harbor-app-ui`'s `appearance.rs`, `design_system.rs`, `tab_rail` overlays (`CompactFlyout`/`HiddenPopover`), `workspace/pane_overlays.rs`, `search_bar.rs`, `palette.rs`, and popup modules so docked Tab Rail remains clean flat chrome over host Acrylic while all floating overlays compose cohesive iOS 27 Liquid Glass, automatically bypassing glass passes in opaque/WARP modes.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Glass optics & primitive contract | `harbor-widget` widgets → `SceneGraph` / `BackdropRenderer` | Finite validated `GlassRecipe`, up to 8 shapes, `melt`/`soft`, outset, clip stack, optional `ProgressiveBlur` params | Single-pass GPU glass/progressive-blur rendering over paint-order framebuffer pyramid with static-region caching |
| Async luminance feedback | `BackdropRenderer` → `Runtime` → descendant `BuildCx` | Eligible surface ID (`shortest side <= 88 dp`, `Auto`, untinted) | Non-blocking previous-frame `luma`, hysteresis-filtered `GlassTone`, and smooth `darkness` factor |
| Visual transform & lens capture | `harbor-widget` motion/lens widgets → `frame_encoder` / renderers | Scoped 2D `(scale_x, scale_y, translate)` and optional `LensContentCapture` subtree | Synchronized glass+foreground deformation (zero-cost at identity) and `uContent` texture for lens label refraction/fringe |
| Runtime animation & input | `GlassMotion` (`Flex`/`Drift`/`Lens`/`Morph`) ↔ `Runtime` & `PointerListener`/`DragRecognizer` | Pointer events, `now: Instant`, `Theme.reduced_motion` | Exact spring/rubber-band state, `ControlFlowEffect::Poll`/`Wait` scheduling, and immediate snap under `reduced_motion` |
| Product design & degradation | `harbor-app` `ResolvedAppearance` + adapter `DeviceType` → `harbor-app-ui` & `BackdropRenderer` | Active preset (`Dark`/`Light`/`HighContrast`), `reduced_transparency`, `reduced_motion`, `window_active`, GPU adapter type | Resolved floating-island `GlassAppearance` recipes on hardware GPUs or zero-pass opaque solid surfaces under WARP / accessibility fallback |

## End-to-End Tests

### Optical fidelity and multi-shape melting
- **Given:** A hardware or WARP test scene with high-contrast terminal/colored content behind two adjacent `GlassButton`s inside a `GlassGroup` (`melt > 0`) and a `Clear` glass surface.
- **When:** A frame is encoded and rendered.
- **Then:** Corners exhibit continuous Squircle curvature, the two buttons seamlessly melt into one SDF contour with continuous outer shadow and vivid rim highlights, edge pixels refract background content nonlinearly, and foreground button labels remain sharp and unwarped.

### Progressive blur on scrollable glass lists
- **Given:** A `ScrollView` wrapped in `ProgressiveBlur` (`top` and `bottom` bands) containing scrolled tab/palette rows.
- **When:** Content scrolls beneath the top/bottom edges.
- **Then:** Blur radius increases smoothly across the configured edge band without hard seam lines, while middle rows remain completely sharp.

### Asynchronous adaptive luminance (`Auto Tone`)
- **Given:** An untinted small `GlassButton` (`height <= 88 dp`, `appearance: Auto`) positioned over a dark region that subsequently changes to a bright region.
- **When:** Multiple frames render without blocking the UI thread.
- **Then:** The renderer asynchronously reports the updated lowest-mip `luma`, the button crosses the hysteresis threshold, smoothly transitions `darkness` over ~`0.3 s` to `Light` glass, and flips its descendant foreground label contrast accordingly.

### Tactile `Flex`, `Lens` foreground refraction, and `Morph` menu
- **Given:** A `GlassSegmentedControl` and a `GlassMenu` trigger inside a `GlassToolbar`, with `reduced_motion = false`.
- **When:** The user presses and drags across segments, then presses the menu trigger.
- **Then:** The dragged segment capsule lifts into a `Lens` that magnifies/refracts underlying labels with chromatic edge fringe and stretches/squashes with velocity (`Drift`); the menu trigger's glass smoothly morphs (`Morph`) from the toolbar into the menu popup with continuous SDF union and settles back to `ControlFlowEffect::Wait`.

### Clean Docked Tab Rail and Floating Rail / Pane Overlays
- **Given:** A multi-pane Harbor workspace in `Expanded`, `Compact`, and `Hidden` rail modes on Dark and Light presets.
- **When:** The user views the docked rail at rest, hovers a compact/hidden rail trigger or multi-pane top indicator, drags tabs, or opens Command Palette / Search Bar.
- **Then:** Docked `Expanded` and `Compact` rails render cleanly and flat over host Acrylic with `0` `Primitive::Glass`, `0` `Primitive::ProgressiveBlur`, `0` offscreen backdrop VRAM, no `6 dp` gap, and bottom-anchored action buttons; floating `CompactFlyout`, `Hidden` button, and `HiddenPopover` render with the unified iOS 27 `Regular` glass recipe; multi-pane top indicators expand on hover into `GlassGroup` control islands without stealing permanent terminal rows; terminal glyphs remain pixel-sharp throughout.

### Accessibility, `reduced_motion`, and WARP degradation
- **Given:** Harbor running with `reduced_transparency = true`, `HighContrast` preset, `reduced_motion = true`, or a `wgpu::DeviceType::Cpu` (WARP) adapter.
- **When:** Full workspace chrome and overlays (Tab Rail, Search Bar, Command Palette, Pane islands, Menus) are rendered and interacted with.
- **Then:** Opaque/WARP modes emit `0` glass backdrop primitives and `0` offscreen backdrop VRAM bytes while maintaining legible borders and focus rings; `reduced_motion` snaps all transitions immediately with `0` animation `Poll` frames.

## Decisions

- **Choice:** Port the full iOS 27 Liquid Glass engine natively in Rust/wgpu (Mipmap pyramid, `GlassRecipe`, Squircle, `GlassGroup` melting, `ProgressiveBlur`, async `Auto Tone`, 2D visual `Transform`, `uContent` lens capture, and `Flex`/`Drift`/`Lens`/`Morph` physics) without porting web DOM `src/capture/`.
  **Reason/source:** User decision in `/grimoire-refine`; recorded in [ADR 0146](../adr/0146-full-native-liquid-glass-engine-and-compositing.md).
- **Choice:** Deliver Harbor's practical glass control set first (`GlassSurface`, `GlassButton`, `GlassToolbar`, `GlassTabBar`, `GlassSegmentedControl`, `GlassMenu`, `GlassContextMenu`, `GlassHighlight`), keeping `GlassSwitch`, `GlassSlider`, and `GlassPad` as follow-up reusable primitives.
  **Reason/source:** User decision in `/grimoire-refine`; recorded in [ADR 0146](../adr/0146-full-native-liquid-glass-engine-and-compositing.md).
- **Choice:** Restrict native Liquid Glass strictly to floating overlay layers (`CompactFlyout`, `Hidden` button & `HiddenPopover`, pane control islands, Broadcast/Maximized pills, `SearchBar`, `CommandPalette`, popups, `Scratchpad`, `Notifications`, `Tooltip`, and context menus) backed by a shared Mipmap pyramid with soft hardware observation budgets (`<= 2.5 ms` p95 / `<= 64 MiB` VRAM at `2560x1440@2.0x`), while keeping persistent docked Tab Rail (`Expanded` and `Compact`) clean flat chrome (`0` in-window glass, `0` `ProgressiveBlur`, `0` backdrop VRAM) over host Acrylic and preserving mandatory opaque fallback for WARP, `reduced_transparency`, and `HighContrast`.
  **Reason/source:** User decision in `/grimoire-refine` (`2026-12-28`: glass should only exist on floating overlay layers); recorded in revised [ADR 0147](../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md) (superseding [ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)).
- **Choice:** Keep docked `Expanded` and `Compact` Tab Rail flat with bottom action buttons and no `6 dp` floating-island gap, unify floating rail overlays (`CompactFlyout`, `HiddenPopover`) onto `GlassSpec::regular(is_dark)` with transparent fill and `12 dp` Squircle radius, and keep `[appearance]` TOML free of shader knobs.
  **Reason/source:** User decision in `/grimoire-refine` (`2026-12-28`); consistent with [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), and [ADR 0147](../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md).
- **Choice:** Add and permanently retain an interactive `harbor-widget` sandbox example (`crates/harbor-widget/examples/glass_gallery.rs`, configured with `required-features = ["winit"]`) starting in the first engine slice so `harbor-widget` stages (`T0001`–`T0006`, `T0009`) are each visually and interactively verifiable before `harbor-app-ui` integration (`T0007`–`T0008`), where visual verification switches to the main Harbor application.
  **Reason/source:** User decision in `/grimoire-refine` (scoping per-ticket visual verification without mutating product UI prematurely).

## Test Plan

- **Unit & contract tests (`harbor-widget` & `harbor-app-ui`):** `GlassRecipe` interpolation and matrix math, Squircle SDF/outset bounds, `SpringSpec` `(response, damping_ratio)` & impulse/rubber-band convergence, `Auto Tone` hysteresis, `GlassGroup` shape collection, `reduced_motion` zero-poll snapping, and opaque/HighContrast/WARP zero-backdrop primitive assertions.
- **Interactive widget sandbox (`glass_gallery`):** Permanently retain `crates/harbor-widget/examples/glass_gallery.rs` (configured in `crates/harbor-widget/Cargo.toml` with `required-features = ["winit"]`, launched via `cargo run -p harbor-widget --features winit --example glass_gallery`) as the reusable visual and interactive verification sandbox for `harbor-widget` tickets (`T0001`–`T0006`, `T0009`). Include high-contrast/colorful background switching and `Dark`/`Light`/`HighContrast`/`reduced_transparency`/`reduced_motion` toggles so each engine and control slice can be inspected directly before `harbor-app-ui` wiring. From `T0007` onward, visual verification switches directly to the main Harbor application (`harbor-app`) alongside full `harbor-app-ui` and WARP GPU regression, with final whole-chrome hardware benchmarking and multi-DPI sign-off in `T0010`.
- **GPU pixel tests (WARP explicit test mode):** `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1` covering Mipmap pyramid blur, Squircle/melt/rim/shadow/glow rendering, `ProgressiveBlur`, `uContent` lens refraction + fringe, sRGB parity, and static cache invariance.
- **Hardware GPU benchmark & VRAM gate:** Run `scripts/profiling/bench_liquid_glass.ps1` (updating `crates/harbor-widget/examples/glass_chrome_bench.rs` to represent concurrent floating overlays under the overlay-only glass policy) on discrete hardware and record median/p95 frame time and VRAM against the `2.5 ms` / `64 MiB` soft targets at `2560x1440@2.0x`.
- **Workspace hygiene & visual review:** Run `pwsh -NoProfile -File scripts/dev/check_quick.ps1`; perform manual visual/DPI (`1.0x`, `1.5x`, `2.0x`) and readability verification across Dark, Light, HighContrast, and Reduced Transparency modes on active and inactive windows.

## Out of Scope

- Porting upstream browser DOM capture (`src/capture/`), CSS/font/video rasterization, or React bindings.
- Cross-window desktop capture or replacing Windows host Acrylic/DirectComposition ([ADR 0026](../adr/0026-unified-window-backdrop-tint-chain.md)).
- Exposing raw blur, refraction, rim, or shader tuning knobs in `config.toml` ([ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).
- Coupling terminal `[colors]` palettes to application chrome appearance ([ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md)).
- Applying in-window `Primitive::Glass`, `ProgressiveBlur`, or glass hover capsules onto persistent docked Tab Rail chrome (`Expanded` and `Compact`).
- Replacing the vertical Tab Rail with a top horizontal tab bar, making the `Expanded` rail overlay-cover terminal text, or adding permanent vertical-space-consuming per-pane titlebars.
- Wiring `GlassSwitch`, `GlassSlider`, or `GlassPad` into Harbor product workflows in this wave (tracked as follow-up reusable widget primitives).

## Future Evolution

- **Follow-up reusable controls:** Implement `GlassSwitch`, `GlassSlider` (coast, tick detents, end-of-track rubber-banding), and `GlassPad` in `harbor-widget` atop the `Lens` + `Drift` + `Flex` primitives established by this spec.
- **Integrated-GPU adaptive quality tier:** If future integrated-GPU profiling shows sustained whole-chrome p95 above target budgets, introduce automatic pyramid density/LOD clamping on integrated adapters without changing the public widget API.
