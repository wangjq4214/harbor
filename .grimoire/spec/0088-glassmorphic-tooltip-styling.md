# Glassmorphic Tooltip Styling

**Spec ID:** 0088
**Status:** Draft
**Date:** 2026-12-25
**Sources:** [Issue #395](https://github.com/wangjq4214/harbor/issues/395), [Issue #275](https://github.com/wangjq4214/harbor/issues/275), [Issue #392](https://github.com/wangjq4214/harbor/issues/392), User clarification conversation (2026-12-25), [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0076](../adr/0076-native-liquid-glass-material-port.md), [ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md), [ADR 0140](../adr/0140-harbor-widget-layered-external-api-design.md)

## Requirements

1. **Configurable `TooltipStyle` contract in `harbor-widget`:**
   - Add `TooltipStyle` to [crates/harbor-widget/src/theme.rs](../../crates/harbor-widget/src/theme.rs) and expose `pub tooltip: TooltipStyle` on `Theme`, validated inside `Theme::validate()`.
   - Re-export `TooltipStyle` from `harbor_widget::style` ([crates/harbor-widget/src/style.rs](../../crates/harbor-widget/src/style.rs)) and root/`prelude` consistent with `ControlStyle` and `SplitDividerStyle` ([ADR 0140](../adr/0140-harbor-widget-layered-external-api-design.md)).
   - Support configuring:
     - `foreground: Color`
     - `background: Paint` (solid or gradient)
     - `border: Border` (or `Option<Border>`)
     - `radius: f32`
     - `padding: Insets`
     - `shadow: Option<BoxShadow>`
     - `backdrop: Option<ControlBackdrop>` (reusing the existing validated `ControlBackdrop` mechanism)
   - Provide a readable opaque `TooltipStyle::default()` so `Tooltip` is decoupled from `Theme.button.normal`.
   - Remove the legacy `alpha < 1.0` fallback to `Theme::default().button.normal` in `Tooltip::build` ([crates/harbor-widget/src/widgets/tooltip.rs](../../crates/harbor-widget/src/widgets/tooltip.rs)) so translucent glass fills are honored directly.
   - *(Explicit assumption)* Optionally allow a per-instance `.style(TooltipStyle)` override on `Tooltip` for standalone `harbor-widget` consumers; application call sites in `harbor-app-ui` omit per-site overrides and inherit `Theme.tooltip`.

2. **Centralized `harbor-app-ui` Liquid Glass tooltip recipe:**
   - Add a dedicated, centrally managed tooltip recipe `GlassAppearance::tooltip_for(appearance)` in [crates/harbor-app-ui/src/appearance.rs](../../crates/harbor-app-ui/src/appearance.rs) and wire it into `Theme.tooltip` inside `theme_for(...)` ([crates/harbor-app-ui/src/appearance/design_system.rs](../../crates/harbor-app-ui/src/appearance/design_system.rs)).
   - All application `Tooltip::new(...)` call sites—currently [crates/harbor-app-ui/src/search_bar.rs](../../crates/harbor-app-ui/src/search_bar.rs) and [crates/harbor-app-ui/src/tab_rail/items.rs](../../crates/harbor-app-ui/src/tab_rail/items.rs), plus any future sites—automatically inherit the recipe via `ThemeProvider` with no per-site styling duplication.
   - Keep tooltip glass styling strictly code-level (no new `config.toml` shader knobs, per [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md)) and strictly decoupled from terminal color palettes (per [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md)).

3. **Optical legibility and text sharpness over dense terminal content:**
   - In translucent Dark and Light presets, use a dedicated tooltip surface recipe with higher veil opacity / frost legibility than general `SearchBar` / `CommandPalette` panels so text remains crisp and high-contrast over dense monospace terminal content and varied bright/dark surfaces.
   - Pair the translucent surface with compact rounded corners, hairline specular rim/border treatment, compact padding, and a soft outer shadow.
   - Preserve the terminal and UI text sharpness invariant ([ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)): foreground tooltip text is painted after the backdrop filter and never passes through blur or edge refraction.

4. **Opaque / `HighContrast` fallback and instant `reduced_motion` behavior:**
   - When `appearance.opaque_surfaces()` is active (`reduced_transparency`, unavailable Acrylic, or `HighContrast`), `Theme.tooltip` sets `backdrop: None` and emits `0` `Primitive::Backdrop` nodes and `0` offscreen backdrop texture bytes ([ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)).
   - Under `opaque_surfaces()`, use an opaque high-contrast surface (`ProductTokens::surface_elevated` / `surface_opaque_base`) with `border_subtle` (or `border_strong` at `2.0` dp with no soft shadow in `HighContrast`).
   - Keep `Tooltip` show/hide strictly immediate (`Cell<bool>` + `invalidate_paint()`, no entrance/exit animation), naturally honoring `Theme.reduced_motion` with zero motion frames and avoiding `Primitive::Backdrop` opacity-channel artifacts.

5. **Preserved tooltip interaction and layout invariants:**
   - Preserve non-focusable, non-capturing hover behavior (`hit_test() == false`, no focus stop, no pointer capture, clicks and scrolling pass through).
   - Preserve `Portal` clip escape, preferred right-side placement with left-side flip, viewport-edge clamping, text wrapping and ellipsizing, and immediate dismissal on exit, press, wheel scroll, cancel, unmount, or committed target move.
   - Keep tooltip rendering scoped to `Portal` as a transient single hover overlay consistent with the whole-chrome Liquid Glass gate ([ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)).

## Solution

Decouple `Tooltip` styling from `Theme.button.normal` by introducing `TooltipStyle` in `harbor-widget`'s `theme.rs`, storing `pub tooltip: TooltipStyle` on `Theme`, validating it in `Theme::validate()`, and re-exporting it from `harbor_widget::style` (and root/`prelude`). `TooltipStyle::default()` remains opaque and readable for standalone widget consumers.

Update `Tooltip::build` and `Hint::paint_primitives` in [crates/harbor-widget/src/widgets/tooltip.rs](../../crates/harbor-widget/src/widgets/tooltip.rs) to consume `cx.theme().tooltip` (without the legacy `alpha < 1.0` fallback to `Theme::default().button.normal`), apply `TooltipStyle.padding` and `TooltipStyle.radius`, and emit primitives in z-order:

1. Optional `Primitive::OuterShadow` (when `shadow` is configured)
2. Optional `Primitive::Backdrop` (when `backdrop` is `Some(...)`, matching the tooltip's rect and normalized corner radius)
3. `Primitive::Quad` with `TooltipStyle.background` (`Paint::Solid` or `Paint::LinearGradient`) and corner radius
4. Optional `Primitive::Border` (when border width `> 0.0` and visible)
5. `Primitive::Text` lines in `TooltipStyle.foreground`

Keep `Hover`'s zero-delay `Cell<bool>` visibility state, `Target::post_layout` geometry tracking, `Target::handle_event` capture-phase dismissal, and `Hint::hit_test() == false` unchanged.

In `harbor-app-ui`, define `GlassAppearance::tooltip_for(appearance)` in [crates/harbor-app-ui/src/appearance.rs](../../crates/harbor-app-ui/src/appearance.rs) alongside the existing shared glass recipes, returning:
- For translucent Dark and Light presets: a dedicated Liquid Glass material (`ControlBackdrop`), slightly stronger translucent veil `Paint` for readability over dense terminal output, hairline rim/border, compact corner radius, compact padding, and a soft outer `BoxShadow`.
- For `opaque_surfaces()` (`reduced_transparency`, unavailable Acrylic, `HighContrast`): `backdrop: None`, opaque `surface_elevated` / `surface_opaque_base` fill, `border_subtle` (or `border_strong` at `2.0` dp in `HighContrast`), and no soft shadow in `HighContrast`.

Wire `GlassAppearance::tooltip_for(appearance)` centrally inside `theme_for(...)` in [crates/harbor-app-ui/src/appearance/design_system.rs](../../crates/harbor-app-ui/src/appearance/design_system.rs) into `theme.tooltip`. Every application `Tooltip::new(...)` call site automatically receives the styled recipe through `ThemeProvider`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Widget theme & style facade | `harbor-widget::theme` / `style` → `Tooltip` | Validated `TooltipStyle` (`foreground`, `background`, `border`, `radius`, `padding`, `shadow`, `backdrop`) | Decoupled `Theme.tooltip` token validated by `Theme::validate()` with opaque default |
| Tooltip painter | `Tooltip::build` → `Hint::paint_primitives` | `TooltipStyle` (from `Theme.tooltip` or optional instance override), viewport `Rect`, `TextMetrics` | Z-ordered `OuterShadow` → `Backdrop` → `Quad` → `Border` → sharp `Text` primitives; zero motion; preserved clamping and `hit_test() == false` |
| App glass recipe | `harbor-app-ui::appearance` (`ProductTokens` + `GlassAppearance::tooltip_for`) → `theme_for` | `ResolvedAppearance` (preset, `window_active`, `opaque_surfaces()`, `reduced_motion`) | Translucent Dark/Light glass tooltip recipe or zero-`Backdrop` opaque / `HighContrast` fallback |
| App tooltip inheritance | `theme_for` / `ThemeProvider` → `harbor-app-ui` `Tooltip::new` sites | Standard `Tooltip::new(text)` usage without per-site style overrides | Uniform tooltip appearance across `search_bar.rs`, `tab_rail/items.rs`, and future call sites |

## End-to-End Tests

### Dark and Light translucent glass tooltip over terminal content
- **Given:** Application appearance is set to translucent Dark or Light with Acrylic/transparency enabled.
- **When:** The user hovers over a tooltipped control (e.g., in `search_bar` or `tab_rail`) positioned above dense terminal text.
- **Then:** The tooltip paints immediately with optional `OuterShadow`, a `Backdrop` primitive matching its rounded bounds, a translucent `Quad` fill with stronger veil legibility than general panel chrome, an optional hairline `Border`, and crisp unblurred `Text` lines rendered on top.

### Opaque and `HighContrast` fallback emits zero backdrop passes
- **Given:** `appearance.opaque_surfaces()` is true (`reduced_transparency`, unavailable Acrylic, or `HighContrast`).
- **When:** The user hovers over a tooltipped control.
- **Then:** `Theme.tooltip.backdrop` is `None`, the emitted scene contains `0` `Primitive::Backdrop` nodes, the fill is an opaque high-contrast surface (`border_strong` at `2.0` dp and no soft shadow in `HighContrast`), and text remains clearly legible.

### Instant display and `Theme.reduced_motion` invariance
- **Given:** Either `Theme.reduced_motion == false` or `Theme.reduced_motion == true`.
- **When:** The pointer enters, moves away from, presses on, scrolls, or cancels over a tooltipped target.
- **Then:** Tooltip visibility toggles immediately in the same `Runtime::update` turn with no entrance/exit animation, no extra `Poll` frames, and identical geometry and dismissal timing across both `reduced_motion` settings.

### Decoupling from transparent `Theme.button` and preserved interaction invariants
- **Given:** A `Theme` whose `button.normal.background` is `Color::TRANSPARENT` while `theme.tooltip` remains at its default opaque recipe (or a custom translucent glass recipe).
- **When:** The user hovers over a `Tooltip`, clicks through an overlapping hint, presses Escape/Enter on the focused child, scrolls, or resizes the viewport.
- **Then:** `Tooltip` follows `Theme.tooltip` (opaque by default, translucent when explicitly styled as glass) rather than falling back to `Theme::default().button.normal`; it never captures pointer input, steals focus, blocks clicks/scrolling, flickers, or escapes viewport bounds.

### Centralized inheritance across application tooltip call sites
- **Given:** Multiple `harbor-app-ui` call sites use `Tooltip::new(...)` without per-site style overrides (`crates/harbor-app-ui/src/search_bar.rs`, `crates/harbor-app-ui/src/tab_rail/items.rs`).
- **When:** `theme_for` resolves Dark, Light, `HighContrast`, and opaque appearance presets.
- **Then:** Every tooltip site receives the exact same `Theme.tooltip` styling for the active `ResolvedAppearance` preset without duplicating recipe values at call sites or coupling colors to the active terminal color palette.

## Decisions

- **Choice:** Keep `Tooltip` show/hide strictly instant (no entrance/exit animation in #395).
  - **Reason/source:** Confirmed by user (2026-12-25); avoids `Primitive::Backdrop` opacity-channel artifacts and extra `Poll` animation turns, preserves existing immediate-hover behavior, and naturally satisfies `Theme.reduced_motion`. Future spring/fade tooltip motion is deferred to [Issue #392](https://github.com/wangjq4214/harbor/issues/392) Phase C.
- **Choice:** Define a dedicated, centrally managed tooltip glass recipe (`GlassAppearance::tooltip_for`) wired through `theme_for` into `Theme.tooltip`.
  - **Reason/source:** Confirmed by user (2026-12-25); follows [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md) (centralized code-level glass presets, not `config.toml`), [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md) (chrome independent of terminal palettes), and [ADR 0076](../adr/0076-native-liquid-glass-material-port.md) (`BackdropFilter` / liquid-glass material).
- **Choice:** Enforce higher veil opacity / frost legibility on tooltips than general `SearchBar` / `CommandPalette` panels, with compact rounded corners, hairline border/rim, and soft elevation; degrade to `backdrop: None` (`0` `Primitive::Backdrop` nodes) under `opaque_surfaces()`.
  - **Reason/source:** Confirmed by user (2026-12-25); satisfies [Issue #395](https://github.com/wangjq4214/harbor/issues/395) contrast goals and [ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md) degradation and text-sharpness invariants.
- **Choice:** Introduce `TooltipStyle` in `harbor-widget::theme`, add `pub tooltip: TooltipStyle` to `Theme`, validate it in `Theme::validate()`, and re-export it from `harbor_widget::style`.
  - **Reason/source:** Aligns with [ADR 0140](../adr/0140-harbor-widget-layered-external-api-design.md) (`style` canonical facade, `Insets` value type, unified validation boundary) and existing `Theme` fields (`button`, `icon_button`, `divider`).
- **Choice:** *(explicit assumption)* Exact numeric tuning constants for the tooltip recipe—such as ~`8.0` dp corner radius, compact `Insets::symmetric(10.0, 6.0)` padding, specific translucent veil alpha/blur sigma/shadow blur offsets—are chosen during implementation and verified visually on Dark, Light, and `HighContrast` GPU renders.
  - **Reason/source:** User selected a dedicated centrally managed recipe with higher legibility and compact rounding/elevation without pinning exact numeric constants.
- **Choice:** *(explicit assumption)* Support an optional `.style(TooltipStyle)` override on `Tooltip` only if helpful for standalone `harbor-widget` consumers; `harbor-app-ui` call sites do not pass per-site overrides.
  - **Reason/source:** Preserves `harbor-widget` reusability ([ADR 0064](../adr/0064-widget-and-application-component-ownership.md)) while keeping application tooltips centrally governed.

## Test Plan

- **Widget unit & mounted tests ([crates/harbor-widget/tests/tooltip.rs](../../crates/harbor-widget/tests/tooltip.rs)):**
  - Verify `transparent_control_theme_still_produces_opaque_readable_help` passes because `Theme.tooltip` is independent of `Theme.button`.
  - Verify custom translucent `TooltipStyle` (with gradient/translucent fill, `ControlBackdrop`, border, `OuterShadow`, custom radius, and `Insets` padding) emits primitives in the expected z-order without triggering the legacy opaque fallback.
  - Verify `Theme::validate()` rejects non-finite or negative `TooltipStyle` scalars/colors where applicable.
  - Verify existing placement, clamping, `Portal` clip escape, non-focusable/non-capturing, scroll/press/cancel dismissal, and `reduced_motion` invariance tests continue to pass (updating `hint_rect` radius matchers as needed if default radius changes).
- **App appearance unit tests ([crates/harbor-app-ui/src/appearance/design_system.rs](../../crates/harbor-app-ui/src/appearance/design_system.rs)):**
  - Assert `theme_for` populates `theme.tooltip` with `backdrop.is_some()` for translucent Dark and Light presets, and `backdrop.is_none()` for `reduced_transparency`, unavailable Acrylic, and `HighContrast` (`opaque_surfaces()`).
  - Assert `HighContrast` uses `border_strong` at `2.0` dp and omits soft shadow.
  - Assert tooltip styling does not depend on terminal color palettes.
- **GPU visual verification (WARP):**
  - Run `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1` with tooltip GPU coverage across Dark, Light, `HighContrast`, and opaque-surface fallback presets.
- **Fast local & workspace gates:**
  - Run `pwsh -NoProfile -File scripts/dev/check_quick.ps1` and `cargo test --workspace`.

## Out of Scope

- Interactive or focusable popovers, buttons, or rich forms inside `Tooltip`.
- Coupling tooltip chrome colors directly to active terminal color palettes ([ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md)).
- User-facing `config.toml` knobs for tooltip glass blur, refraction, tint, or shadow parameters ([ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md)).
- Entrance/exit tooltip fade/spring animations or hover delay (deferred to [Issue #392](https://github.com/wangjq4214/harbor/issues/392) Phase C).

## Future Evolution

- If [Issue #392](https://github.com/wangjq4214/harbor/issues/392) Phase C introduces spring/fade tooltip transitions—or if `Primitive::Backdrop` gains an overall opacity/alpha channel—revisit `Tooltip`'s instant `Cell<bool>` visibility path to adopt `Widget Animation` with `Theme.reduced_motion` snapping.
- If a future `BackdropRenderer` optimization replaces per-filter crop textures with a shared blurred backdrop pyramid ([ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)), tooltips benefit automatically through `ControlBackdrop` with no `TooltipStyle` schema change.
