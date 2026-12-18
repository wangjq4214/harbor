# Promote Generic Widget Primitives and Composites into `harbor-widget`

**Source:** [Spec 0063](../../spec/0063-promote-generic-widget-primitives-and-composites.md), [ADR 0064](../../adr/0064-widget-and-application-component-ownership.md), [ADR 0070](../../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0080](../../adr/0080-unify-child-cardinality-and-replacement-semantics.md), [ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md)
**Ticket folder:** `.grimoire/ticket/0003-generic-widget-promotion/`
**Status:** Done

## Overview

Promote 11 generic UI capabilities and composite widgets from `harbor-app-ui` and `harbor-app` into `harbor-widget` while preserving [ADR 0064](../../adr/0064-widget-and-application-component-ownership.md) ownership boundaries, synchronously migrate every existing application consumer, and remove replaced ad-hoc code:

- Foundational utilities & compact presentation: `Color::from_srgb*`, `KeyChord::display_parts()`, `Keycap` / `ShortcutBadge`, and `Badge`.
- Control backdrop & icon-button unification: `ControlStyle::pressed_backdrop`, full hit-box backdrop coverage in `ControlSurface`, and `IconButton::focusable(bool)` replacing `popup_icon_button_for`.
- Overlay & menu stack: `ModalBarrier`, `AnchoredOverlay` (viewport clamp/flip), `ModalOverlay`, and keyboard-navigable `Menu` / `MenuItem`.
- Form & disclosure composites: `SelectableText`, `Disclosure`, and `FormField`.
- Virtualized scrolling & text preview: shared measured-advance wrapping helpers, uniform-height `VirtualList`, and `LineNumberedTextView` replacing `PreviewContent` while preserving the 2-clip GPU budget.
- Pointer gesture infrastructure: `DragRecognizer` handling threshold gating and pointer capture/cancel lifecycle, leaving tab drop/dwell-merge policy in `harbor-app`.

## Delivery Surfaces

- **Widget Primitives & Composites (`harbor-widget`):** `crates/harbor-widget/src/scene/primitive.rs`, `theme.rs`, `widgets.rs`, `lib.rs`, `widgets/control_surface.rs`, `widgets/icon_button.rs`, `widgets/shortcut_map.rs`, `widgets/text_label.rs`, plus new widget modules (`modal_barrier.rs`, `anchored_overlay.rs`, `modal_overlay.rs`, `menu.rs`, `keycap.rs`, `badge.rs`, `selectable_text.rs`, `disclosure.rs`, `form_field.rs`, `virtual_list.rs`, `line_numbered_text_view.rs`, `drag_recognizer.rs`).
- **Application UI Consumers (`harbor-app-ui`):** `crates/harbor-app-ui/src/appearance.rs`, `appearance/design_system.rs`, `confirmation.rs`, `confirmation/preview.rs`, `group_popup.rs`, `palette.rs`, `quick_save.rs`, `search_bar.rs`, `tab_rail.rs`, `workspace.rs`.
- **Application Gesture Consumer (`harbor-app`):** `crates/harbor-app/src/tab_drag.rs`.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0003 | T0004 | `Menu` / `MenuItem` context-menu migration in `group_popup.rs` relies on `ModalBarrier` and `AnchoredOverlay` viewport clamping from T0003. |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001, T0002, T0003, T0004, T0005, T0006, T0007 | Shared export barrels `crates/harbor-widget/src/widgets.rs` and `lib.rs` | Each ticket appends only its own `pub mod` and `pub use` entries; trivial merge resolution when executed concurrently. |
| T0001, T0002, T0003 | Shared edits in `crates/harbor-app-ui/src/palette.rs` | T0001 touches `shortcut_badges`/`chord_keys`, T0002 touches `popup_icon_button_for` calls in `profile_input_row`, T0003 touches the outer `Portal`/`FocusScope`/`Align` shell. Keep edits scoped to those distinct functions. |
| T0003, T0004, T0005 | Shared edits in `crates/harbor-app-ui/src/group_popup.rs` | T0004 is explicitly sequenced after T0003 (`render_context_menu`); T0005 touches only the form field `Column` blocks in `render_group_editor`. |
| T0001, T0005, T0007 | Shared edits in `crates/harbor-app-ui/src/tab_rail.rs` | T0001 touches `command_status_badge`, T0005 touches `group_section` collapsible composition, T0007 touches `rail_drag_listener`. |

## Recommended Order

1. **Wave 1 (Parallelizable):** `T0001`, `T0002`, `T0003`, `T0005`, `T0006`, `T0007` have no blocking dependencies on one another and can run in parallel with light merge coordination on export barrels (`widgets.rs`, `lib.rs`) and distinct regions of `palette.rs` / `tab_rail.rs` / `group_popup.rs`.
2. **Wave 2 (After T0003):** `T0004` (`Menu` and `MenuItem`) once `ModalBarrier` and `AnchoredOverlay` are landed and verified.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-color-srgb-keychord-keycap-and-badge.md](./T0001-color-srgb-keychord-keycap-and-badge.md) | Linear `Color::from_srgb*`, `KeyChord::display_parts()`, `Keycap`/`ShortcutBadge`, and `Badge` with migrated callers |
| T0002 | [T0002-control-style-pressed-backdrop-and-icon-button-focusable.md](./T0002-control-style-pressed-backdrop-and-icon-button-focusable.md) | `ControlStyle::pressed_backdrop`, full-hitbox backdrop coverage, and `IconButton::focusable` replacing `popup_icon_button_for` |
| T0003 | [T0003-modal-barrier-modal-overlay-and-anchored-overlay.md](./T0003-modal-barrier-modal-overlay-and-anchored-overlay.md) | `ModalBarrier`, `AnchoredOverlay`, and `ModalOverlay` replacing ad-hoc barriers and modal shells |
| T0004 | [T0004-menu-and-menu-item.md](./T0004-menu-and-menu-item.md) | Keyboard-navigable `Menu` and `MenuItem` migrating `group_popup` context menu |
| T0005 | [T0005-selectable-text-disclosure-and-form-field.md](./T0005-selectable-text-disclosure-and-form-field.md) | `SelectableText`, `Disclosure`, and `FormField` migrating `quick_save`, `group_popup`, and `tab_rail` |
| T0006 | [T0006-text-wrapping-virtual-list-and-line-numbered-text-view.md](./T0006-text-wrapping-virtual-list-and-line-numbered-text-view.md) | Shared wrapping helpers, `VirtualList`, and `LineNumberedTextView` migrating `confirmation/preview` |
| T0007 | [T0007-drag-recognizer-pointer-gesture.md](./T0007-drag-recognizer-pointer-gesture.md) | `DragRecognizer` pointer drag gesture helper migrating `rail_drag_listener` capture lifecycle |
