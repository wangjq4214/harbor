# SelectableText, Disclosure, and FormField

**Ticket ID:** T0005
**Source:** [Spec 0063](../../spec/0063-promote-generic-widget-primitives-and-composites.md) (R7, R8, R11-FormField)
**Status:** Todo

## Goal

Promote `SelectableText`, `Disclosure`, and `FormField` into `harbor-widget` to eliminate repeated `EditableText::read_only(true)` controller boilerplate, ad-hoc expand/collapse toggles, and manual label+input+helper stacks across `harbor-app-ui`.

## Affected Surfaces

- `crates/harbor-widget/src/widgets/selectable_text.rs` (new: `SelectableText`)
- `crates/harbor-widget/src/widgets/disclosure.rs` (new: `Disclosure`)
- `crates/harbor-widget/src/widgets/form_field.rs` (new: `FormField`)
- `crates/harbor-widget/src/widgets.rs`, `lib.rs` (re-exports)
- `crates/harbor-app-ui/src/quick_save.rs` (`review_line`, `source_details_section`, `review_field`)
- `crates/harbor-app-ui/src/group_popup.rs` (form field blocks in `render_group_editor`)
- `crates/harbor-app-ui/src/tab_rail.rs` (`group_section` collapsible header/body composition, keeping server-owned `collapsed` state unchanged)

## Approach

- `SelectableText`: wraps `cx.use_state(|| TextEditingController::new(...))`, syncs text updates when the prop string changes without resetting valid state unnecessarily, and renders `EditableText::read_only(true)` with configurable foreground/text styling.
- `Disclosure`: supports both controlled (`open: bool` + `on_toggle`) and uncontrolled internal `Signal<bool>` state, accepting customizable header/label and collapsible body slots (`WithChildren` `SingleChild` for body).
- `FormField`: renders vertical label + child input slot (`SingleChild`) + optional supporting/error caption slot with configurable gap and styling.
- Migrate `quick_save.rs`, `group_popup.rs`, and `tab_rail.rs` (preserving existing keys, focus handles, and test selectors).

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** None.
- **Coordination risks:** Shared files `group_popup.rs` (edit only `render_group_editor` field blocks), `tab_rail.rs` (edit only `group_section`), and `widgets.rs`/`lib.rs`.

## Acceptance

- [ ] `SelectableText` allows text selection/copy while staying read-only and updating displayed text when rebuilt with new content.
- [ ] `Disclosure` supports both controlled and uncontrolled toggle states and hides/unmounts body content when collapsed.
- [ ] `FormField` renders label, input child, and optional helper/error caption with validated spacing.
- [ ] `quick_save.rs`, `group_popup.rs`, and `tab_rail.rs` migrate to the new widgets with all `quick_save`, `tab_groups`, and `tabs` tests passing.
- [ ] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes.

## Out of Scope

- Rich form validation state management or async field validation rules.
