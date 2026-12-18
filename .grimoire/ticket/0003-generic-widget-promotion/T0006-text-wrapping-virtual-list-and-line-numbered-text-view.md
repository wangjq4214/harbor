# Shared Text Wrapping, VirtualList, and LineNumberedTextView

**Ticket ID:** T0006
**Source:** [Spec 0063](../../spec/0063-promote-generic-widget-primitives-and-composites.md) (R9)
**Status:** Todo

## Goal

Expose reusable measured-advance text wrapping/measurement helpers (shared with `TextLabel`), implement a generic uniform-height `VirtualList` backed by `ScrollController`, implement `LineNumberedTextView` on top of `VirtualList`, and migrate `confirmation/preview.rs` while preserving the 2-clip exact GPU budget.

## Affected Surfaces

- `crates/harbor-widget/src/widgets/text_label.rs` (extract/share `AdvanceTable` / `LabelGeometry` / wrapping helpers cleanly)
- `crates/harbor-widget/src/widgets/virtual_list.rs` (new: `VirtualList` with `ScrollController`, `item_count`, `item_height`, visible-window builder/painter + overscan)
- `crates/harbor-widget/src/widgets/line_numbered_text_view.rs` (new: `LineNumberedTextView` built on `VirtualList`, gutter/divider/alternating row tint, wrap cache invalidation)
- `crates/harbor-widget/src/widgets.rs`, `lib.rs` (re-exports)
- `crates/harbor-app-ui/src/confirmation/preview.rs` and `crates/harbor-app-ui/src/confirmation.rs`

## Approach

- Share glyph-advance caching and width-constrained grapheme wrapping between `TextLabel` and `LineNumberedTextView` so wrapping behavior stays single-sourced.
- Build `VirtualList` to query `ScrollController::metrics()` (`offset`, `viewport_extent`) and compute the `[start, end)` visible item window (plus small overscan) in $O(1)$ using uniform item height, laying out/painting only visible rows while reporting total content height to `ScrollView`.
- Implement `LineNumberedTextView` on `VirtualList` (accepting pre-escaped lines `Arc<Vec<String>>`, `ScrollController`, text/gutter/divider/alternating-tint colors), caching wrapped visual rows keyed by width and `TextMetrics` fallback and invalidating on `prepare_text_geometry`.
- Migrate `crates/harbor-app-ui/src/confirmation/preview.rs` to delegate presentation to `LineNumberedTextView` (retaining `harbor_terminal::safe_preview_line` in `harbor-app` / `confirmation`) and verify `confirmation.rs` remains within the 2-clip exact GPU budget (`GlassPanel` + `ScrollView`).

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** None.
- **Coordination risks:** Shared edits in `widgets.rs` / `lib.rs`. Ensure `PreviewContent` public/test API expectations in `confirmation/preview.rs` and `confirmation.rs` remain covered.

## Acceptance

- [ ] `VirtualList` renders only the visible item slice (plus overscan) for large item counts and updates cleanly on `ScrollController` scroll events.
- [ ] `LineNumberedTextView` handles proportional ASCII/CJK wrapping, zero-width combining marks, oversized single glyphs, continuation rows without line numbers, right-aligned digit-width gutter, and cache invalidation on `prepare_text_geometry`.
- [ ] `confirmation/preview.rs` delegates to `LineNumberedTextView` without duplicating `AdvanceTable`/wrap-cache logic, passes all existing preview and confirmation tests, and preserves the 2-clip GPU budget (`HARBOR_TEST_GPU=dx12-warp` passes).
- [ ] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes.

## Out of Scope

- Variable-height item measurement in `VirtualList` v1.
- Moving terminal escape sanitization (`harbor_terminal::safe_preview_line`) into `harbor-widget`.
