# ControlStyle Pressed Backdrop and IconButton Focusable Unification

**Ticket ID:** T0002
**Source:** [Spec 0063](../../spec/0063-promote-generic-widget-primitives-and-composites.md) (R11-ControlStyle/IconButton)
**Status:** Done

## Goal

Close the gap that forced `harbor-app-ui` to bypass `IconButton` with `popup_icon_button_for`: add `ControlStyle::pressed_backdrop`, ensure `ControlSurface` renders backdrop/hover/pressed feedback across the full control hit box, add `IconButton::focusable(bool)`, and migrate all `popup_icon_button*` call sites.

## Affected Surfaces

- `crates/harbor-widget/src/theme.rs` (`ControlStyle::pressed_backdrop`, `validate()`)
- `crates/harbor-widget/src/widgets/control_surface.rs` (backdrop state resolution for pressed/hovered/selected/normal)
- `crates/harbor-widget/src/widgets/interactive_region.rs` and `crates/harbor-widget/src/widgets/icon_button.rs` (`focusable(bool)`, full-hitbox layout/centering)
- `crates/harbor-app-ui/src/search_bar.rs`, `palette.rs`, `quick_save.rs`, `appearance.rs`

## Approach

- Add `pub pressed_backdrop: Option<ControlBackdrop>` to `ControlStyle` (default `None`), updating `ControlStyle::validate()` and `ControlSurface::paint` so enabled pressed controls resolve `pressed_backdrop.or(hovered_backdrop).or(normal_backdrop)`.
- Expose `focusable(bool)` on `IconButton` (default `true`, forwarded to `InteractiveRegion::focusable`) and ensure `IconButton` pads/centers its `Icon` inside the full control allocation so hover/pressed backdrop covers the entire hit box.
- Migrate `search_bar.rs`, `palette.rs` (`profile_input_row`), and any `quick_save.rs` uses to `IconButton` configured with `ControlStyle` backdrops, then remove `popup_icon_button` and `popup_icon_button_for`.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** None.
- **Coordination risks:** Shared edits in `palette.rs` (keep scoped to `profile_input_row` and imports). Check `crates/harbor-widget` tests and `crates/harbor-app-ui` search/palette/quick-save tests that assert exact backdrop primitives.

## Acceptance

- [x] `ControlStyle::pressed_backdrop` is validated and painted when pressed in `ControlSurface`, verified by `harbor-widget` tests.
- [x] `IconButton::focusable(false)` skips `Tab`/`Shift+Tab` traversal while retaining click activation and full-hitbox glass hover/pressed backdrop feedback.
- [x] `popup_icon_button` and `popup_icon_button_for` are removed from `crates/harbor-app-ui/src/search_bar.rs` with all existing search, palette, and GPU (`dx12-warp`) tests passing.
- [x] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes.

## Out of Scope

- Moving `glass_icon_button_style` or Harbor-specific `GlassAppearance` recipes into `harbor-widget`.
