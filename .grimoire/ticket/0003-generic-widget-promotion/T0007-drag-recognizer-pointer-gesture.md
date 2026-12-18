# DragRecognizer Pointer Drag Gesture Helper

**Ticket ID:** T0007
**Source:** [Spec 0063](../../spec/0063-promote-generic-widget-primitives-and-composites.md) (R10)
**Status:** Done

## Goal

Promote threshold-gated pointer drag gesture mechanics (`DragRecognizer`) into `harbor-widget` and migrate `tab_rail::rail_drag_listener` and pointer-capture bookkeeping in `tab_drag.rs`, while keeping tab-grouping and dwell-merge domain policy in `harbor-app`.

## Affected Surfaces

- `crates/harbor-widget/src/widgets/drag_recognizer.rs` (new: `DragRecognizer` / `PointerListener` drag integration), `widgets.rs`, `lib.rs`
- `crates/harbor-app-ui/src/tab_rail.rs` (`rail_drag_listener`)
- `crates/harbor-app/src/tab_drag.rs` (remove redundant `captured_pointer` / threshold boilerplate delegated to `DragRecognizer`, keep `TabDropTarget`, `evaluate_drop_target`, and `HOVER_MERGE_DWELL`)

## Approach

- Provide `DragRecognizer` in `harbor-widget` managing: press origin recording (capture phase or normal phase as configured), configurable distance threshold in logical pixels (defaulting to e.g. 6.0dp), automatic `ctx.capture_pointer(pointer_id)` on threshold crossing, `on_start`/`on_move`/`on_end`/`on_cancel` callbacks, and guaranteed `ctx.release_pointer(pointer_id)` on release, cancel, or conflicting down.
- Migrate `rail_drag_listener` in `tab_rail.rs` to use `DragRecognizer` and simplify `TabDragController` in `tab_drag.rs` to own domain session state (`dragged_tab`, `TabDropTarget`, `HOVER_MERGE_DWELL`, `TabDragVisual` signal) without reimplementing raw pointer capture bookkeeping.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** None.
- **Coordination risks:** Shared edits in `tab_rail.rs` (scoped to `rail_drag_listener`) and `widgets.rs`/`lib.rs`. Keep `TabDragController` unit tests in `tab_drag.rs` and `tab_groups` UI tests in `harbor-app-ui` passing.

## Acceptance

- [x] `harbor-widget` unit/mounted tests verify `DragRecognizer` sub-threshold release does not trigger drag/capture, threshold crossing captures pointer once, and `PointerPhase::Cancel` / `Up` cleanly releases pointer and invokes `on_cancel` / `on_end`.
- [x] `tab_rail.rs` and `tab_drag.rs` use `DragRecognizer` with duplicate pointer-capture tracking removed, and all `tab_drag` and `tab_groups` tests pass.
- [x] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes.

## Out of Scope

- Promoting `TabDragController`, `TabDropTarget`, or dwell-to-merge tab grouping semantics into `harbor-widget`.
