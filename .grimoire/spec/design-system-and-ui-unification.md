# Application Design System and UI Unification

**Updated:** 2027-01-02
**Sources:** [Issue #460](https://github.com/wangjq4214/harbor/issues/460), User `/grimoire-refine` decisions (2027-01-02), [appearance.rs](../../crates/harbor-app-ui/src/appearance.rs), [design_system.rs](../../crates/harbor-app-ui/src/appearance/design_system.rs), [tokens.rs](../../crates/harbor-app-ui/src/appearance/design_system/tokens.rs), [controls.rs](../../crates/harbor-app-ui/src/appearance/design_system/controls.rs), [theme.rs](../../crates/harbor-app-ui/src/appearance/design_system/theme.rs), [chrome.rs](../../src/chrome.rs), and all UI surface modules under `crates/harbor-app-ui/src/` (including [tab_popup.rs](../../crates/harbor-app-ui/src/tab_popup.rs))
**ADRs:** [ADR 0026](../adr/0026-unified-window-backdrop-tint-chain.md), [ADR 0057](../adr/0057-widget-vector-icons-without-font-glyphs.md), [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md), [ADR 0064](../adr/0064-widget-and-application-component-ownership.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0077](../adr/0077-extensible-exclusive-application-popups.md), [ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md), [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md), [ADR 0146](../adr/0146-full-native-liquid-glass-engine-and-compositing.md), [ADR 0147](../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md), [ADR 0150](../adr/0150-dpi-aware-terminal-font-and-geometry-scaling.md), [ADR 0155](../adr/0155-tab-manual-rename-preset-color-tags-and-pinned-close-protection.md)

## Requirements

Establish one cohesive, disciplined design language across all Harbor application chrome and overlays so docked chrome, floating overlays, modals, pills, banners, inputs, lists, and notifications read as a single craft-grade desktop developer terminal across `Dark`, `Light`, `HighContrast`, opaque/`reduced_transparency`, `reduced_motion`, and inactive-window modes.

### R1. Unified Design Token System
- Define a complete semantic token system in `crates/harbor-app-ui/src/appearance/design_system/`:
  - **Spacing & density scale:** Standardize on the `4, 8, 12, 16, 24, 32, 48` dp rhythm so intra-group spacing is strictly smaller than inter-group spacing and content maintains breathing room without dead whitespace or ad-hoc odd/one-off gaps and insets.
  - **Corner radius ladder & concentric nesting:** Use one ordered radius scale:
    - `4 dp` — micro surfaces (keycaps, inline badges, tiny tags),
    - `6 dp` — compact surfaces (rail rows, tooltips, compact toggles),
    - `8 dp` — standard controls (standard action buttons `Primary`/`Secondary`/`Danger`, text inputs, terminal frame, nested inner containers),
    - `12 dp` — floating panels, modals, popovers, and the flat docked Tab Rail's `Clear` sliding selection capsule ([ADR 0147](../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)),
    - `full-pill` — strictly reserved for compact floating HUD/status pills (Broadcast, Maximized, Pane hover pill, corner ghost pills) and selection capsules.
    - Inner nested radii derive from outer radius minus inset padding (`inner_radius ≈ max(0, outer_radius - inset)`). In particular, while the flat docked Tab Rail has no outer `12 dp` panel border and keeps its `12 dp` `Clear` capsule per ADR 0147, inner row/selection surfaces inside `12 dp` floating rail overlays (`CompactFlyout`, `HiddenPopover`) must use concentric inner radii (e.g., `6 dp` or `8 dp`) rather than nesting a `12 dp` radius inside a `12 dp` panel. Components of the same category share the exact same radius everywhere.
  - **Typography hierarchy:** Expand `TextRole` beyond its current 5 roles to cover display, title, heading/section, body/label, caption/supporting, micro, keycap, and mono-badge roles (plus warning/status), with aligned/tabular numeric presentation for readouts such as search match counts, line numbers, progress percentages, and badge counts. Every overlay, dialog, and panel presents one clear focal point with restrained weight emphasis (never bolding everything simultaneously); secondary metadata stays subordinate yet legible across glass and opaque modes.
  - **Border/hairline widths & icon metrics:** Standardize hairline widths (normal, strong, high-contrast, focus ring) and Lucide SDF icon metrics ([ADR 0057](../adr/0057-widget-vector-icons-without-font-glyphs.md))—sizes, stroke weights, and icon-to-label gaps—across chrome, menus, and buttons.
  - **Semantic color roles:** Resolve all surface, text, icon, border, accent, status/severity, selection, hover/pressed, and focus-ring colors through `ProductTokens` for `Dark`, `Light`, `HighContrast`, opaque/`reduced_transparency`, and inactive-window states, strictly separate from terminal `[colors]` palettes ([ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md)).
- Eliminate unjustified hardcoded colors, corner radii, text `.scale(...)` literals, and ad-hoc spacing values outside `crates/harbor-app-ui/src/appearance/`.

### R2. Named Surface, Material & Elevation Tiers
- Replace ad-hoc `GlassAppearance` panel constructors with a small, explicit set of named surface tiers:
  - Window / docked chrome (flat surface directly over host Acrylic per [ADR 0026](../adr/0026-unified-window-backdrop-tint-chain.md)),
  - Elevated floating panel (`CompactFlyout`, `HiddenPopover`, `CommandPalette`, `SearchBar`, `Scratchpad`),
  - Compact HUD / status pill (Broadcast, Maximized, Pane hover pill, resting indicator bar, corner ghost pills),
  - Modal dialog (Confirmation, Quick Save, Resume, Disconnect, Pane Modal),
  - Toast / notice (`NotificationCard` in root `Portal` per [ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md)),
  - Tooltip.
- Each tier defines coherent backdrop/glass material, corner radius, border/hairline contrast, shadow/elevation, and opaque fallback behavior while keeping raw shader parameters out of `config.toml` ([ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).
- Strictly preserve the overlay-only Liquid Glass policy and shared Mipmap pyramid budget ([ADR 0146](../adr/0146-full-native-liquid-glass-engine-and-compositing.md), [ADR 0147](../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)): docked `Expanded`/`Compact` Tab Rail emits `0` outer panel glass and `0` `ProgressiveBlur`, with at most `1` `12 dp` `Clear` sliding selection capsule (suppressed while `CompactFlyout` is mounted), and WARP/`reduced_transparency`/`HighContrast` emit `0` glass passes and `0` offscreen backdrop VRAM.
- Avoid gratuitous gradients/neon glows, decorative icon-chip clutter, card-inside-card stacking, and doubled borders.

### R3. Consolidated Component Primitives & Control Grammar
- Rationalize bespoke button styles and surface helpers into reusable `harbor-app-ui` / `harbor-widget` primitives (respecting crate ownership in [ADR 0064](../adr/0064-widget-and-application-component-ownership.md) and preferring `view!` composition per [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)):
  - Button variants: `Primary`, `Secondary`, `Quiet`/ghost, `IconButton`, `Danger`/destructive (standard action buttons use crisp `8 dp` rounded rectangles), and segmented/pill controls (reserved for compact HUD/toggle clusters),
  - List rows (shared hover/press/selected/disabled/focus-ring feedback and height/padding rhythm),
  - Text inputs (unified fill, border, radius, padding, and focus treatment),
  - Keycap badges and status pills,
  - Section headers,
  - Modal and popover shells (unifying header/body/footer anatomy and `PopupSlot` exclusivity per [ADR 0077](../adr/0077-extensible-exclusive-application-popups.md) and [ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md)).
- Ensure consistent sizing, hit targets, visual alignment along shared axes, structural indentation for hierarchy, content-driven layouts (no uniform equal-sized cards for heterogeneous content), non-color state cues (pairing color with icons, labels, shapes, progress, or border/focus treatments), and motion curves that snap immediately under `reduced_motion` ([ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md)).

### R4. End-to-End Surface Audit & Migration
Audit and migrate all application chrome and overlay surfaces to the unified token system, named surface tiers, and consolidated primitives:
- **Docked chrome:** title bar ([chrome.rs](../../src/chrome.rs)), Tab Rail ([tab_rail.rs](../../crates/harbor-app-ui/src/tab_rail.rs), [items.rs](../../crates/harbor-app-ui/src/tab_rail/items.rs), [overlays.rs](../../crates/harbor-app-ui/src/tab_rail/overlays.rs), [drag.rs](../../crates/harbor-app-ui/src/tab_rail/drag.rs)), pane split dividers ([workspace.rs](../../crates/harbor-app-ui/src/workspace.rs)), and broadcast-input warning chrome.
- **Floating overlays & HUDs:** Command Palette ([palette.rs](../../crates/harbor-app-ui/src/palette.rs), preserving availability/focus semantics per [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md)), Search Bar ([search_bar.rs](../../crates/harbor-app-ui/src/search_bar.rs)), Scratchpad ([scratchpad.rs](../../crates/harbor-app-ui/src/scratchpad.rs), preserving layering per [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)), Pane Overlays ([pane_overlays.rs](../../crates/harbor-app-ui/src/workspace/pane_overlays.rs)), Copy Mode ([copy_mode.rs](../../crates/harbor-app-ui/src/copy_mode.rs)), Quick Select ([quick_select.rs](../../crates/harbor-app-ui/src/quick_select.rs)), and Notification Cards ([notifications.rs](../../crates/harbor-app-ui/src/notifications.rs)).
- **Modals & Popups:** Confirmation ([confirmation.rs](../../crates/harbor-app-ui/src/confirmation.rs), [preview.rs](../../crates/harbor-app-ui/src/confirmation/preview.rs)), Quick Save ([quick_save.rs](../../crates/harbor-app-ui/src/quick_save.rs), [project_review.rs](../../crates/harbor-app-ui/src/quick_save/project_review.rs)), Group Popup ([group_popup.rs](../../crates/harbor-app-ui/src/group_popup.rs)), Tab Popup ([tab_popup.rs](../../crates/harbor-app-ui/src/tab_popup.rs), preserving ADR 0155 circular swatches and white selected ring), Resume Overlay ([resume_overlay.rs](../../crates/harbor-app-ui/src/resume_overlay.rs)), Disconnect ([disconnect.rs](../../crates/harbor-app-ui/src/disconnect.rs)), and Pane Modal ([pane_modal.rs](../../crates/harbor-app-ui/src/pane_modal.rs)).

### R5. Cross-Theme Cohesion, Accessibility & Anti-Drift Guardrails
- Maintain visual balance, legible contrast, non-color state indicators, and inactive-window dimming across `Dark`, `Light`, `HighContrast`, opaque/`reduced_transparency` (and WARP), and `reduced_motion` presets ([ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).
- Provide a static source-hygiene anti-drift test/check (unit test in `crates/harbor-app-ui` and/or integrated into `scripts/dev/check_quick.ps1`) scanning `crates/harbor-app-ui/src/` outside `appearance/` and `tests/` to reject raw `Color {` / `Color::rgba` / `Color::rgb`, magic `.scale(...)` literals, raw corner-radius literals, and ad-hoc non-token spacing literals (e.g., raw `.gap(...)` / `Insets::*` outside semantic spacing tokens). Support an explicit allowlist comment escape hatch for justified cases (such as ADR 0155's true-circle swatch ring where explicitly documented), reaching zero unjustified drift once all surfaces migrate.

### R6. Pre-Delivery Desktop Matrix Visual Verification
- Provide a repeatable offscreen/WARP scene screenshot capture utility/example rendering realistic workspace content (long tab titles, deep file paths, multi-pane splits, CJK/emoji text, error states) across Harbor's desktop matrix:
  - Window sizes & layouts: wide desktop (`1920x1080` / `2560x1440`), compact/narrow window (`800x600` / `CompactFlyout` rail), and multi-pane splits.
  - DPI scaling: `1.0x` (100%), `1.5x` (150%), and `2.0x` (200%) per [ADR 0150](../adr/0150-dpi-aware-terminal-font-and-geometry-scaling.md).
  - Appearance & accessibility modes: `Dark`, `Light`, `HighContrast`, opaque (`reduced_transparency`), and inactive-window states.
- Perform final manual visual inspection on the live Harbor desktop application across the matrix, checking every item against [Issue #460](https://github.com/wangjq4214/harbor/issues/460)'s 6 design principles (corners & shapes, spacing & whitespace, alignment & layout, typography & hierarchy, color & decoration, product identity).

## Solution

Layer the unified design language strictly inside `crates/harbor-app-ui/src/appearance/` (plus minimal title-bar alignment in `src/chrome.rs` and any genuinely domain-agnostic helpers promoted to `harbor-widget` per [ADR 0064](../adr/0064-widget-and-application-component-ownership.md)):

- **Token foundation (`design_system/tokens.rs`):** Centralize spacing (`4/8/12/16/24/32/48` dp), radius ladder (`4/6/8/12` + `full-pill` + concentric helper `inner_radius = max(0, outer_radius - inset)`), border/hairline widths, Lucide SDF icon metrics, and `ProductTokens` semantic color roles for all appearance presets and window active states.
- **Surface tiers (`appearance.rs` & `design_system/theme.rs`):** Consolidate ad-hoc `GlassAppearance` constructors into named surface tier builders backed by `GlassStyle` on translucent hardware GPUs and solid opaque surfaces under `reduced_transparency`, `HighContrast`, or WARP ([ADR 0147](../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)).
- **Control & shell primitives (`design_system/controls.rs`):** Expand `TextRole` (including tabular-numeral readout helper), unify `ControlRole` (`Primary`, `Secondary`, `Quiet`, `IconButton`, `Danger`, `Segmented`/`Pill`, `Selection`, `Checkbox`) with `8 dp` standard button radius, and provide shared list-row, input, keycap-badge, status-pill, section-header, and modal/popover shell builders composed via `view!` ([ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)).
- **Anti-drift guardrail:** Add a static source-hygiene scanner covering `crates/harbor-app-ui/src/` outside `appearance/` and `tests/` with explicit inline allow-comment support so regressions fail fast during tests / `check_quick.ps1`.
- **Visual verification harness:** Add a repeatable offscreen/WARP screenshot capture utility/example rendering realistic workspace fixtures across the viewport × DPI × appearance matrix, paired with final manual inspection in the live desktop app.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Design token contract | `design_system/tokens.rs` → `appearance.rs`, `controls.rs`, `theme.rs`, UI views | `ResolvedAppearance` (preset, `reduced_transparency`, `reduced_motion`, `software_renderer`, `window_active`) | Semantic spacing, radius ladder + concentric helper, hairline widths, icon metrics, and `ProductTokens` colors isolated from terminal themes |
| Surface tier & glass policy | `appearance.rs` → `harbor-app-ui` overlays/chrome & `harbor-widget` `BackdropFilter` | Named surface tier + `ResolvedAppearance` | Cohesive material/border/shadow/radius recipe obeying ADR 0147 (0 outer docked glass, zero-pass opaque/WARP fallback) |
| Control & shell primitives | `design_system/controls.rs` → all feature views | `BuildCx`, `ProductTokens`, semantic role, `view!` children | Consistent `8 dp` standard buttons, HUD pills, rows, inputs, keycaps, status pills, headers, and modal/popover shells with unified states and `reduced_motion` snapping |
| Window chrome alignment | `src/chrome.rs` ↔ `ProductTokens` / docked chrome surface | Window active state and appearance preset | Visually aligned native title bar and docked rail without altering backdrop tint chain (ADR 0026) |
| Anti-drift static check | `crates/harbor-app-ui` test / `scripts/dev/check_quick.ps1` → `crates/harbor-app-ui/src/` | Rust sources outside `appearance/` and `tests/` | Fails on raw color, magic `.scale(...)`, raw radius, or ad-hoc `.gap(...)` / `Insets::*` literals lacking an explicit justified allow comment |
| Visual matrix capture harness | Offscreen/WARP example or utility → `harbor-app-ui` + `harbor-widget` | Realistic workspace fixtures + `(viewport, dpi, appearance)` matrix | Repeatable PNG captures covering wide/compact/multi-pane, `1.0x`/`1.5x`/`2.0x`, and Dark/Light/HC/opaque/inactive modes for pre-delivery review |

## End-to-End Tests

### Unified button, input, and concentric radius grammar
- **Given:** Modal dialogs, popovers, search bar, and command palette rendered in `Dark`, `Light`, and `HighContrast`.
- **When:** Standard action buttons (`Primary`, `Secondary`, `Danger`), text inputs, list rows, keycaps, and floating HUD pills are measured and rendered.
- **Then:** Standard buttons use crisp `8 dp` rounded rectangles (no longer `16 dp` full pills); full-pill shapes appear only on compact HUD/status pills and selection capsules; nested inner radii align concentrically with `max(0, outer_radius - inset)`; identical component categories share identical radii across every surface.

### Overlay-only Liquid Glass and opaque/WARP fallback preserved
- **Given:** A multi-pane workspace with `Expanded`/`Compact` docked Tab Rail, `CompactFlyout`, `CommandPalette`, `SearchBar`, and `NotificationCard`.
- **When:** Rendered on translucent hardware GPU vs. `reduced_transparency = true`, `HighContrast`, or WARP (`software_renderer = true`).
- **Then:** Docked `Expanded`/`Compact` rails emit `0` outer panel glass and `0` `ProgressiveBlur` (at most `1` `12 dp` `Clear` selection capsule, suppressed when `CompactFlyout` is mounted); opaque/HC/WARP modes emit `0` glass/backdrop primitives and `0` offscreen backdrop VRAM with legible borders and focus rings.

### Anti-drift static hygiene check catches regressions
- **Given:** A temporary raw `Color { ... }`, `Color::rgba(...)`, magic `.scale(0.87)`, raw radius literal, or ad-hoc `.gap(...)` / `Insets::*` spacing literal added inside `crates/harbor-app-ui/src/` outside `appearance/` and `tests/` without an allow comment.
- **When:** The static anti-drift test / `check_quick.ps1` runs.
- **Then:** The check fails identifying the offending file and line; justified exceptions carrying the explicit allow comment pass; the completed migration ships with zero unjustified exceptions.

### Cross-surface visual cohesion across desktop matrix
- **Given:** The offscreen/WARP screenshot harness and the live Harbor desktop app populated with realistic content (long tab titles, deep file paths, multi-pane splits, CJK/emoji text, error states).
- **When:** Captured across `1920x1080`/`2560x1440`, `800x600`/`CompactFlyout`, multi-pane splits × `1.0x`/`1.5x`/`2.0x` DPI × `Dark`/`Light`/`HighContrast`/opaque/inactive modes.
- **Then:** All captures pass item-by-item inspection against Issue #460's 6 design principles—no clipped text, no crowded edges, aligned axes/numerals, restrained weight/decoration, no doubled borders/card-in-card stacking, and clear non-color state cues.

### ADR 0155 tab popup preservation
- **Given:** `TabContextMenu` and `GroupContextMenu` opened in `Dark`, `Light`, and `HighContrast`.
- **When:** Migrated to the unified design language in `tab_popup.rs` and `group_popup.rs`.
- **Then:** All 7 preset color swatches plus Clear remain visible unclipped in one row as true circles with the outer white selected ring, while surrounding menu chrome, rows, icons, and rename input follow the unified tokens and radii.

## Decisions

- **Choice:** Standard action buttons (`Primary`, `Secondary`, `Danger`) shift from `16 dp` full pills to crisp `8 dp` rounded rectangles, using one ordered radius ladder (`4 dp` micro, `6 dp` compact, `8 dp` standard controls/inputs/frame, `12 dp` floating panels/modals/popovers/docked selection capsule, and `full-pill` strictly for compact floating HUD/status pills and selection capsules) with concentric nested radii (`inner_radius ≈ max(0, outer_radius - inset)`).
  - **Reason/source:** Confirmed by user in `/grimoire-refine` (2027-01-02, A1); enforces Issue #460 Principle 1 (Corners & Shapes).
- **Choice:** Enforce anti-drift via a static source-hygiene test/check scanning `crates/harbor-app-ui/src/` outside `appearance/` and `tests/` for raw `Color {` / `Color::rgba` / `Color::rgb`, magic `.scale(...)` literals, raw radius literals, and ad-hoc non-token `.gap(...)` / `Insets::*` spacing literals, with an explicit allowlist comment escape hatch.
  - **Reason/source:** Confirmed by user in `/grimoire-refine` (2027-01-02, A2); keeps design tokens durable after migration.
- **Choice:** Verify the pre-delivery desktop visual matrix using both a repeatable offscreen/WARP scene screenshot capture utility/example and final manual visual inspection on the live Harbor desktop app.
  - **Reason/source:** Confirmed by user in `/grimoire-refine` (2027-01-02, A3); satisfies Issue #460's desktop matrix DoD reproducibly.
- **Choice:** Deliver via this living spec plus 4 independently verifiable tickets in `.grimoire/ticket/0002-design-system-and-ui-unification/`, explicitly including [tab_popup.rs](../../crates/harbor-app-ui/src/tab_popup.rs) (added in [ADR 0155](../adr/0155-tab-manual-rename-preset-color-tags-and-pinned-close-protection.md)) in the modals & popups scope.
  - **Reason/source:** Confirmed by user in `/grimoire-refine` (2027-01-02, A4); maps cleanly to natural surface boundaries without losing newly added popups.
- **Choice:** *(Explicit assumption)* Keep the static anti-drift check incremental during migration by tracking remaining unmigrated modules as temporary explicit exemptions until all 4 tickets land, tightening to zero unjustified exemptions in the final ticket.
  - **Reason/source:** Allows `T0001` to establish and test the guardrail immediately without blocking parallel migration of `T0002` and `T0003`.
- **Choice:** *(Explicit assumption)* Exact numeric values for newly added `TextRole` scales, icon sizes, and hairline widths will be calibrated within the `4/8/12/16/24/32/48` dp rhythm and existing `harbor-app-ui` font baseline ([ADR 0142](../adr/0142-independent-terminal-and-ui-font-fallback-chains.md) / [ADR 0150](../adr/0150-dpi-aware-terminal-font-and-geometry-scaling.md)) during `T0001` without altering `[font.ui]` config defaults.
  - **Reason/source:** Issue #460 mandates disciplined roles and relative hierarchy rather than freezing exact fractional font scale ratios upfront.

## Test Plan

- **Unit & contract tests (`harbor-app-ui`):** Token completeness across `Dark`/`Light`/`HighContrast`/opaque/inactive modes, concentric radius helper, surface tier material/fallback invariants (including ADR 0147 docked-rail zero-outer-glass assertions), `ControlRole` state styling (`Primary`/`Secondary`/`Danger` at `8 dp`), `TextRole` hierarchy ordering, `reduced_motion` snapping, and the static source-hygiene anti-drift test.
- **GPU pixel tests (WARP explicit test mode):** `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`.
- **Repeatable visual matrix screenshots:** Run the offscreen/WARP capture utility against realistic workspace content across `1920x1080`/`2560x1440`, `800x600`/`CompactFlyout`, multi-pane splits × `1.0x`/`1.5x`/`2.0x` DPI × `Dark`/`Light`/`HighContrast`/opaque/inactive states, and inspect outputs directly.
- **Live desktop visual review:** Manually inspect the real Harbor application against Issue #460's 6 Design Principles checklist.
- **Local quick gate:** `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (verifying `fmt`, docs, layout, lockfiles, and any wired anti-drift check).

## Out of Scope

- Mixing terminal ANSI/palette color themes into application chrome ([ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md)).
- Exposing raw Liquid Glass shader, blur, refraction, or rim tuning parameters in `config.toml` ([ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).
- Exceeding ADR 0147's overlay-only Liquid Glass policy or VRAM/frame-time budget on docked chrome.
- Changing terminal emulation behavior, PTY handling, or non-UI backend/IPC protocols.
- Recording new `CONTEXT.md` or ADR entries prior to implementation completion (candidate ADR deferred to post-implementation distillation).

## Future Evolution

- After implementation completes and visual sign-off passes, distill the settled token grammar, named surface tiers, and anti-drift policy into a durable ADR via `grimoire-record`.
- Consider extending the anti-drift static check to any future application UI crate if presentation modules expand beyond `crates/harbor-app-ui/src/`.
