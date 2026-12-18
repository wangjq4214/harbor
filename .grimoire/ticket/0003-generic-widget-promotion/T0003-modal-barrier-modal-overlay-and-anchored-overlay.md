# ModalBarrier, AnchoredOverlay, and ModalOverlay

**Ticket ID:** T0003
**Source:** [Spec 0063](../../spec/0063-promote-generic-widget-primitives-and-composites.md) (R1, R2, R6)
**Status:** Done

## Goal

Promote generic overlay building blocks—`ModalBarrier`, `AnchoredOverlay`, and `ModalOverlay`—into `harbor-widget`, and migrate existing pointer barriers, modal dialog shells, and anchored popup wrappers in `harbor-app-ui`.

## Affected Surfaces

- `crates/harbor-widget/src/widgets/modal_barrier.rs` (new: `ModalBarrier`)
- `crates/harbor-widget/src/widgets/anchored_overlay.rs` (new: `AnchoredOverlay` with `Point`/`Rect` anchor, viewport clamp/flip, optional barrier/dismiss)
- `crates/harbor-widget/src/widgets/modal_overlay.rs` (new: `ModalOverlay` shell composing `Portal` + `ModalBarrier` + `FocusScope::modal(true)` + `Align` + `ConstrainedBox` + optional `Escape`/outside-click dismiss)
- `crates/harbor-widget/src/widgets.rs`, `lib.rs` (re-exports)
- `crates/harbor-app-ui/src/appearance.rs` (remove `ModalPointerBarrier`, migrate `modal_dialog_with_appearance` to `ModalOverlay`)
- `crates/harbor-app-ui/src/group_popup.rs` (remove `DismissiblePointerBarrier`, migrate `render_group_editor` to `ModalOverlay` and `render_context_menu` shell to `AnchoredOverlay`)
- `crates/harbor-app-ui/src/palette.rs` (migrate outer `Portal`/`FocusScope`/`Align` shell to `ModalOverlay` or `AnchoredOverlay` as appropriate while preserving focus/dismiss behavior)

## Approach

- `ModalBarrier`: `PrimitiveLeaf` filling bounded parent constraints, optionally painting a `Color` scrim, blocking pointer and pointer-boundary events (optionally allowing/blocking wheel), and invoking an optional `on_dismiss` callback on `PointerPhase::Down`.
- `AnchoredOverlay`: mounts inside `Portal`, anchors content at a `Point` or target `Rect` with configurable edge preference and viewport margin, clamps/flips within root viewport bounds (reusing the same viewport-clamping pattern proven in `Tooltip`), and optionally mounts a dismissible `ModalBarrier` + `Escape` dismissal.
- `ModalOverlay`: implements `WithChildren` (`SingleChild`) per [ADR 0080](../../adr/0080-unify-child-cardinality-and-replacement-semantics.md) so `harbor-app-ui` passes `GlassPanel` and product content inside `view!` without coupling `harbor-widget` to `GlassAppearance`.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0004 (`Menu` and `MenuItem` build on `AnchoredOverlay` and `ModalBarrier` in `group_popup.rs`).
- **Coordination risks:** Shared edits in `group_popup.rs` (T0004 runs after T0003) and `palette.rs`. Preserve existing `modal_dialog_with_appearance` consumer behavior in `confirmation.rs`, `disconnect.rs`, and `quick_save.rs`.

## Acceptance

- [x] `ModalBarrier` blocks pointer/hover propagation and triggers `on_dismiss` on pointer down when configured.
- [x] `AnchoredOverlay` clamps/flips content near right/bottom/top/left viewport edges so the popup remains fully inside viewport bounds.
- [x] `ModalOverlay` establishes modal `FocusScope` inside `Portal` with `ModalBarrier` and optional `Escape`/outside-click dismissal.
- [x] `ModalPointerBarrier` and `DismissiblePointerBarrier` are deleted; `appearance.rs`, `group_popup.rs`, and `palette.rs` use the promoted widgets with all existing popup/confirmation/palette/tab-group tests passing.
- [x] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes.

## Out of Scope

- Replacing `PopupSlot` lifetime/generation management in `harbor-app/src/popups.rs`.
- Moving `GlassPanel` or `GlassAppearance` into `harbor-widget`.
