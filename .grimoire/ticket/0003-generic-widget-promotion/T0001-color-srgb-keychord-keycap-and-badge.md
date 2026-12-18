# Color sRGB Conversion, KeyChord Display, Keycap, and Badge

**Ticket ID:** T0001
**Source:** [Spec 0063](../../spec/0063-promote-generic-widget-primitives-and-composites.md) (R4, R5, R11-Badge)
**Status:** Todo

## Goal

Provide linear-light `Color::from_srgb` / `Color::from_srgb_u8` constructors, `KeyChord::display_parts()` formatting, and lightweight `Keycap` / `ShortcutBadge` and `Badge` presentation widgets in `harbor-widget`, and migrate existing consumers in `harbor-app-ui`.

## Affected Surfaces

- `crates/harbor-widget/src/scene/primitive.rs` (`Color::from_srgb`, `Color::from_srgb_u8`)
- `crates/harbor-widget/src/widgets/shortcut_map.rs` (`KeyChord::display_parts`)
- `crates/harbor-widget/src/widgets/keycap.rs` (new: `Keycap`, `ShortcutBadge`), `badge.rs` (new: `Badge`), `widgets.rs`, `lib.rs`
- `crates/harbor-app-ui/src/workspace.rs` (`root_padding` sRGB conversion), `appearance/design_system.rs` (`srgb_channel` / color helpers), `palette.rs` (`chord_keys`, `shortcut_badges`), `tab_rail.rs` (`command_status_badge`)

## Approach

- Implement standard IEC 61966-2-1 sRGB transfer function in `Color::from_srgb(r, g, b, a)` and `Color::from_srgb_u8(r, g, b, a)` (keeping alpha linear).
- Add `KeyChord::display_parts(&self) -> Vec<String>` formatting modifiers (`Ctrl`, `Shift`, `Alt`, `Win`) and normalized key display labels.
- Add `Keycap` (single pill/cap) and `ShortcutBadge` (sequence of keycaps or fallback text) plus `Badge` (compact rounded pill supporting icon or label with configurable fill, border, foreground, padding, and radius) implementing `Component` / `WithChildren` where applicable ([ADR 0080](../../adr/0080-unify-child-cardinality-and-replacement-semantics.md)).
- Migrate `root_padding` (`workspace.rs`), `design_system.rs`, `shortcut_badges` (`palette.rs`), and `command_status_badge` (`tab_rail.rs`) using `harbor_widget::view!` ([ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md)).

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** None.
- **Coordination risks:** Touches shared files `widgets.rs`, `lib.rs`, `palette.rs`, and `tab_rail.rs`; keep changes isolated to `shortcut_badges` and `command_status_badge`.

## Acceptance

- [ ] `Color::from_srgb` and `Color::from_srgb_u8` unit tests verify sRGB-to-linear conversion (0.0, 1.0, midtone, and alpha preservation).
- [ ] `KeyChord::display_parts()` and `Keycap` / `ShortcutBadge` / `Badge` have unit/mounted render tests in `harbor-widget`.
- [ ] `workspace.rs`, `design_system.rs`, `palette.rs`, and `tab_rail.rs` use the promoted `harbor-widget` APIs with inline sRGB/chord duplication removed and existing `harbor-app-ui` tests passing.
- [ ] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes.

## Out of Scope

- Changing Harbor product color tokens or `ProductTokens` semantic palette values.
