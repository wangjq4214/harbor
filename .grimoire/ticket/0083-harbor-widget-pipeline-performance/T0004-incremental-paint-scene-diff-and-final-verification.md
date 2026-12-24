# Incremental paint, scene diff, and final verification

**Ticket ID:** T0004
**Source:** [0083-harbor-widget-pipeline-performance.md](../../spec/0083-harbor-widget-pipeline-performance.md) (Issue `#376`)
**Status:** Todo

## Goal

Eliminate per-node allocations and redundant subtree repaints in `paint_fiber`, accelerate `SceneGraph::diff` and `SceneDelta::coalesce`, record final before/after benchmark comparisons against `T0001`'s baseline, and pass all repository verification gates.

## Affected Surfaces

- `crates/harbor-widget/src/fiber/arena.rs` (per-fiber paint cache state / `PAINT_DIRTY` propagation support as needed)
- `crates/harbor-widget/src/fiber/paint.rs` (single shared `Vec<SceneItem>`, push/pop clip stack, eliminate `fiber.children.clone()`, shared clip storage, `PAINT_DIRTY` clean-subtree paint cache)
- `crates/harbor-widget/src/scene.rs` (fast path in `SceneGraph::diff` for stable non-zero IDs; $O(N)$ `SceneDelta::coalesce`)
- `crates/harbor-widget/src/runtime.rs` (`PAINT_DIRTY` clearing and paint-only `run_paint_pass` integration)

## Approach

- Refactor `paint_fiber_with_clips` to write into one shared `&mut Vec<SceneItem>`, maintain active clips with push/pop on a single reusable stack, stop cloning `fiber.children` and `inherited_clips` per node, and share clip storage across items emitted under the same active clip chain.
- Wire `DirtyFlags::PAINT_DIRTY` (including propagation on layout rect shifts, dirty rebuilds, and paint-only events) so clean subtrees reuse their cached painted output with `paint_order` rebased accurately while keeping `scene_item_slots` and `after_scene_item_slots` IDs stable.
- In `SceneGraph::diff`, add a fast path when incoming items already have stable non-zero IDs so unchanged frames avoid allocating `old_by_id` / `reserved_ids` / `seen_ids` hash structures unnecessarily; preserve fallback ID allocation and duplicate/mixed-ID correctness.
- Replace linear `.find()` / `.position()` lookups in `SceneDelta::coalesce` with an indexed map for $O(N)$ coalescing while preserving exact add/modify/remove cancellation semantics.
- Re-run the `T0001` `criterion` (and optional `dhat`) benchmark suite to record final before/after CPU latency and heap-allocation numbers, then run all required quality gates.

## Dependencies and Coordination

- **Blocked by:** T0003 (builds on incremental layout invalidation boundaries and shared portal collection).
- **Blocks:** None (closes the optimization sequence for `#376`).
- **Coordination risks:** Re-use `T0001`'s exact benchmark scenarios and environment so before/after deltas are directly comparable.

## Acceptance

- [ ] `paint_fiber` uses a single shared output `Vec<SceneItem>`, a push/pop clip stack without per-node `fiber.children.clone()` or redundant `inherited_clips.to_vec()`, shared clip storage, and `PAINT_DIRTY` clean-subtree caching while preserving exact `paint_order` and stable slot IDs.
- [ ] `SceneGraph::diff` uses a fast path for stable non-zero IDs and `SceneDelta::coalesce` runs in $O(N)$ without changing diff or coalesce semantics (including mixed IDs, clip-only changes, add-then-remove cancellation, and remove-then-add modification).
- [ ] Accessibility modes (`high-contrast`, `reduced_transparency`, `reduced_motion`), portal paint ordering, and hit-test/focus behavior remain intact.
- [ ] Final before/after CPU latency and heap-allocation numbers from `crates/harbor-widget/benches/` are recorded alongside `T0001`'s baseline.
- [ ] All quality gates pass:
  - `cargo test --workspace`
  - `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - `cargo clippy --all-targets --all-features -- -D warnings`

## Out of Scope

- GPU shader, render-pass, or `BackdropFilter` optimizations.
- Changing public `harbor-widget` API types beyond internal representation improvements.
