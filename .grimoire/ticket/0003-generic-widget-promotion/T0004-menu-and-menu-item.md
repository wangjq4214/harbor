# Menu and MenuItem

**Ticket ID:** T0004
**Source:** [Spec 0063](../../spec/0063-promote-generic-widget-primitives-and-composites.md) (R3)
**Status:** Done

## Goal

Provide domain-agnostic `Menu` and `MenuItem` widgets in `harbor-widget` with icon/check slot, trailing shortcut/badge slot, disabled/danger styling via `ControlStyle`, separator support, and keyboard navigation, and migrate `group_popup::render_context_menu`.

## Affected Surfaces

- `crates/harbor-widget/src/widgets/menu.rs` (new: `Menu`, `MenuItem`, `MenuEntry` or `WithChildren` composition), `widgets.rs`, `lib.rs`
- `crates/harbor-app-ui/src/group_popup.rs` (migrate `render_context_menu`, remove `menu_item_button`)

## Approach

- Implement `Menu` supporting ordered items and separators (`Separator::horizontal()`), managing highlighted/focused item index and handling `ArrowUp`/`ArrowDown` (wrapping and skipping disabled items), `Home`/`End`, `Enter`/`Space` (invoking active item), and `Escape` (invoking `on_dismiss`).
- Implement `MenuItem` supporting leading optional icon/check slot (fixed width alignment so text aligns across items with and without icons), label, optional trailing accessory/shortcut view, `disabled(bool)`, and caller-provided `ControlStyle` (including destructive/danger styles).
- Migrate `group_popup::render_context_menu` to compose `AnchoredOverlay` + `GlassPanel` + `Menu` / `MenuItem` via `view!`, removing `menu_item_button`.

## Dependencies and Coordination

- **Blocked by:** T0003 (`AnchoredOverlay` and `ModalBarrier` provide the viewport-clamped, dismissible shell for `render_context_menu`).
- **Blocks:** None.
- **Coordination risks:** Coordinates on `group_popup.rs` after T0003 and `widgets.rs`/`lib.rs` exports.

## Acceptance

- [x] `harbor-widget` tests verify `Menu` keyboard navigation (`ArrowDown`/`ArrowUp`/`Home`/`End` skipping disabled items), `Enter`/`Space` activation, `Escape` dismissal, and leading-slot alignment.
- [x] `group_popup::render_context_menu` uses `AnchoredOverlay` + `Menu` / `MenuItem`, `menu_item_button` is removed, and existing `tab_groups` / `popups` tests pass plus new edge-clamping and keyboard-navigation assertions pass.
- [x] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes.

## Out of Scope

- Submenu cascading menus or OS-native Win32 popup menus.
