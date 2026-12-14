# Migrate Application UI Composition to view! Macro

**Spec ID:** 0062
**Status:** Implemented
**Date:** 2026-12-14
**Sources:**
- Conversation refinement on 2026-12-14
- [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)
- [ADR 0032](../adr/0032-view-macro-rust-expression-grammar.md)
- [ADR 0064](../adr/0064-widget-and-application-component-ownership.md)
- [ADR 0066](../adr/0066-widget-local-backdrop-blur-with-application-glass-presets.md)
- [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md)
- [ADR 0079](../adr/0079-defer-root-construction-and-unify-content-slot-boundaries.md)
- [ADR 0080](../adr/0080-unify-child-cardinality-and-replacement-semantics.md)
- Affected UI modules: `crates/harbor-app-ui/src/appearance.rs`, `crates/harbor-app-ui/src/workspace.rs`, `crates/harbor-app-ui/src/confirmation.rs`, `crates/harbor-app-ui/src/palette.rs`, `crates/harbor-app-ui/src/quick_save.rs`, `crates/harbor-app-ui/src/quick_save/project_review.rs`, `crates/harbor-app-ui/src/search_bar.rs`, `crates/harbor-app-ui/src/notifications.rs`, and `crates/harbor-app/src/pane_layout.rs`

## Requirements

1. **Behavior-preserving declarative migration:** Migrate all in-scope multi-layer or dynamic application UI builders to `harbor_widget::view!` with no intentional changes to visual appearance, layout geometry, clipping/GPU budget, focus/keyboard/pointer behavior, reconciliation keys, or hook/state lifetimes:
   - `crates/harbor-app-ui/src/workspace.rs`: `disconnect_panel`
   - `crates/harbor-app-ui/src/confirmation.rs`: `render` and `panel`
   - `crates/harbor-app-ui/src/palette.rs`: `shortcut_badges`, `render`, `profile_input_row`, and `palette_entry_row`
   - `crates/harbor-app-ui/src/quick_save.rs`: `review_field`, `review_header`, `environment_overrides_section`, `source_details_section`, `review_footer`, `naming_step`, and `panel` (adjusting `review_block` usage so headings are not overwritten by `WithChildren::with_children` replacement semantics)
   - `crates/harbor-app-ui/src/quick_save/project_review.rs`: `correction_fields` and `panel`
   - `crates/harbor-app-ui/src/search_bar.rs`: unify outer `Portal::new().keyed(...)` into `view!` and migrate `popup_icon_button` child layout
   - `crates/harbor-app-ui/src/notifications.rs`: `configuration_notification` outer `Portal` → `Align` → glass panel composition
   - `crates/harbor-app/src/pane_layout.rs`: `PaneLayout::build` `Leaf` branch
2. **Composable glass panel component:** Provide an application-owned `WithChildren` (`SingleChild`) glass panel component in `crates/harbor-app-ui/src/appearance.rs` backed by `GlassAppearance` (retaining application ownership of glass presets per ADR 0064, ADR 0066, and ADR 0070) so glass overlays (`disconnect_panel`, `confirmation`, `palette`, `quick_save`, `search_bar`, `notifications`, and `popup_icon_button`) compose as single cohesive `view!` trees instead of splitting at `appearance.panel(cx, inner)`.
3. **Preserve reconciliation keys and hook stability:** Preserve every existing explicit `.keyed(...)` identity (such as `confirmation-*`, `quick-save-*`, `palette-*`, `profile-input-row-*`, `session-search-*`, `disconnect-*`, and `pane-*`) and component-owned hook boundary (`PaletteEditorLifetime`, `QuickSaveLifetime`, `profile_input_row`, and `review_line`) across deferred `view!` construction.
4. **Respect documented exclusions:** Keep single-node wrappers (`review_line`, `review_message`, `review_divider`, `palette_footer`) and thin `impl Component` helpers in `tab_rail.rs` (`tab_row`'s outer `Tooltip`, `rail_action`, `close_tab_button`) handwritten as allowed by ADR 0116.

## Solution

Replace manual `.child()`, `.push_child()`, `View::deferred(...)`, and `.build(cx)` chains in the in-scope modules with `harbor_widget::view!` trees using `=> { ... }` parent blocks, semicolon-terminated child expressions (`IntoChildView`), and native `for` / `if` / `else` control flow. Introduce a `WithChildren<Capability = SingleChild>` glass panel component on `harbor-app-ui::appearance` wrapping `GlassAppearance` so translucent overlays declare their `Portal` / `Align` / `ConstrainedBox` / `FocusScope` / glass card / inner layout in one unbroken tree. For `quick_save::review_block`, compose the section heading inside the `view!` child list (or refactor the helper) rather than passing a pre-populated `Column` as a `view!` parent expression, because `WithChildren::with_children` replaces existing children ([ADR 0080](../adr/0080-unify-child-cardinality-and-replacement-semantics.md)).

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Glass panel component | `harbor-app-ui::appearance` → popup/overlay modules (`workspace`, `confirmation`, `palette`, `quick_save`, `search_bar`, `notifications`) | `GlassAppearance` preset and at most one child attached via `WithChildren` (`SingleChild`) inside `view!` | `BackdropFilter` → `DecoratedBox` tree preserving identical blur sigma, edge refraction, material, border radius, panel fill, panel border, and `content_clip` |
| Split pane leaf composition | `harbor-app::pane_layout` (`PaneLayout::build` `Leaf`) → `harbor_widget::view!` | `LayoutObserver`, `TerminalDecorationPreset::container()`, `Focus`, `terminal_widget_with_focus(...)`, and `pane-{id}-{generation}` key | Deferred `View` tree matching prior layout observation, decoration, focus handle, and key identity |
| Review section heading composition | `quick_save` / `project_review` → `Column` via `view!` | Child block containing section heading and section items without relying on pre-pushed parent children surviving `with_children` | Identical `Column` spacing, alignment, heading key, and child ordering |

## End-to-End Tests

### Glass overlays preserve material, clip budget, and geometry
- **Given:** Mounted workspace or overlay runtime for `search_bar`, `notifications`, `palette`, `confirmation`, `quick_save`, and `disconnect_panel`.
- **When:** Each overlay is opened and rendered after migrating to the `WithChildren` glass panel and `view!`.
- **Then:** Emitted scene primitives (`BackdropMaterial` / `BackdropBlur`, `RoundedQuad` / `PaintedQuad`, `RoundedBorder`, clip stack, and keyed layout rects) match pre-migration behavior without extra clip slots or geometry shifts.

### Interactive popups and split panes preserve focus, shortcuts, and state
- **Given:** Active confirmation overlay, command palette / profile chooser, quick-save naming and project review flow, session search bar, or split pane workspace.
- **When:** Users navigate with Tab/Shift+Tab, arrow keys, Enter, Escape, pointer clicks, and scroll wheel, or trigger state updates across rebuilds.
- **Then:** Modal focus trapping, shortcut suppression/dispatch, scroll offsets, key-retained editor/scroll state, and generation-guarded popup actions behave identically to pre-migration behavior.

## Decisions

- **Choice:** Migrate all high- and medium-yield application UI sites (`disconnect_panel`, `confirmation`, `palette`, `quick_save`, `project_review`, `search_bar`, `notifications`, and `pane_layout` `Leaf`), while keeping single-node wrappers and `tab_rail` thin `impl Component` helpers handwritten.
- **Reason/source:** Conversation refinement on 2026-12-14 and [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md).
- **Choice:** Add an application-owned `WithChildren` (`SingleChild`) glass panel component in `harbor-app-ui::appearance` rather than keeping split `view!` trees around `GlassAppearance::panel(cx, child)` or moving glass presets into `harbor-widget`.
- **Reason/source:** Conversation refinement on 2026-12-14, [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), and preset-ownership boundaries in [ADR 0064](../adr/0064-widget-and-application-component-ownership.md), [ADR 0066](../adr/0066-widget-local-backdrop-blur-with-application-glass-presets.md), and [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md).

## Test Plan

- Run `cargo test -p harbor-app-ui` to verify existing UI tests (`confirmation`, `notifications`, `workspace::tests::*`, `appearance::tests::*`, and integration tests).
- Run `cargo test -p harbor-app` to verify `pane_layout` and application UI controller tests.
- Run `cargo clippy` across workspace / affected crates (`harbor-app-ui`, `harbor-app`) with no new warnings.

## Out of Scope

- Automated CI lints or custom gates enforcing `view!` usage.
- Migrating internal widget implementations inside `crates/harbor-widget/src/widgets/`.
- Migrating single-node wrappers (`review_line`, `review_message`, `review_divider`, `palette_footer`) or thin `impl Component` helpers in `tab_rail.rs`.
- Changing any visual styling, layout dimensions, key names, or interaction behavior.
