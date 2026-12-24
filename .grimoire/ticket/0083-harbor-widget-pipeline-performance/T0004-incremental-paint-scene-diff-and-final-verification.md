# Incremental paint, scene diff, and final verification

**Ticket ID:** T0004
**Source:** [0083-harbor-widget-pipeline-performance.md](../../spec/0083-harbor-widget-pipeline-performance.md) (Issue `#376`)
**Status:** Done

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

- [x] `paint_fiber` uses a single shared output `Vec<SceneItem>`, a push/pop clip stack without per-node `fiber.children.clone()` or redundant `inherited_clips.to_vec()`, shared clip storage, and `PAINT_DIRTY` clean-subtree caching while preserving exact `paint_order` and stable slot IDs.
- [x] `SceneGraph::diff` uses a fast path for stable non-zero IDs and `SceneDelta::coalesce` runs in $O(N)$ without changing diff or coalesce semantics (including mixed IDs, clip-only changes, add-then-remove cancellation, and remove-then-add modification).
- [x] Accessibility modes (`high-contrast`, `reduced_transparency`, `reduced_motion`), portal paint ordering, and hit-test/focus behavior remain intact.
- [x] Final before/after CPU latency and heap-allocation numbers from `crates/harbor-widget/benches/` are recorded alongside `T0001`'s baseline.
- [x] All quality gates pass:
  - `cargo test -p harbor-widget` & `cargo test -p harbor-app-ui` (pass; `cargo test --workspace` had 2 unrelated `harbor-server` tests failing due to missing bundled `x64/OpenConsole.exe` and 1 parallel pipe flake that passed under `--test-threads=1`)
  - `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1` (pass)
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (pass)
  - `cargo clippy --all-targets --all-features -- -D warnings` (pass)

## Before / After Benchmarks

Compared against `T0001` baseline (`4e24b1f2` base `1ae1475a`, Windows, Rust 1.100.1, `bench` profile) via:
- `cargo bench -p harbor-widget --bench pipeline_allocs`
- `cargo bench -p harbor-widget --bench pipeline_bench -- --quick`

| Scenario | Allocs (Before → After) | Bytes (Before → After) | CPU median µs (Before → After) | CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| workspace_chrome/update_signal | 3153 → 309 | 965352 → 130996 | 289.16 → 28.84 | -90.0% |
| workspace_chrome/update_resize | 2154 → 2167 | 923195 → 512711 | 188.18 → 142.56 | -24.2% |
| workspace_chrome/update_hover | 3170 → 514 | 966128 → 163983 | 265.20 → 42.44 | -84.0% |
| workspace_chrome/stage_reconcile | 1061 → 740 | 110273 → 98121 | 59.52 → 49.31 | -17.2% |
| workspace_chrome/stage_layout | 941 → 0 | 84724 → 0 | 69.44 → 3.91 | -94.4% |
| workspace_chrome/stage_paint | 737 → 75 | 648099 → 48684 | 59.53 → 3.63 | -93.9% |
| workspace_chrome/stage_scene_diff_unchanged | 83 → 75 | 32496 → 26772 | 10.09 → 4.11 | -59.3% |
| workspace_chrome/stage_scene_diff_one_modified | 83 → 75 | 32496 → 26772 | 7.37 → 4.20 | -43.0% |
| workspace_chrome/stage_scene_coalesce | 83 → 79 | 97896 → 55008 | 5.85 → 6.15 | +5.2% |
| tab_rail/update_signal | 2515 → 2198 | 633512 → 397896 | 132.17 → 125.99 | -4.7% |
| tab_rail/update_resize | 1523 → 1580 | 604862 → 425542 | 82.84 → 76.70 | -7.4% |
| tab_rail/update_hover | 2519 → 571 | 633432 → 184024 | 146.68 → 37.89 | -74.2% |
| tab_rail/stage_reconcile | 1074 → 907 | 99458 → 93422 | 49.75 → 42.81 | -14.0% |
| tab_rail/stage_layout | 626 → 0 | 47244 → 0 | 32.67 → 2.33 | -92.9% |
| tab_rail/stage_paint | 533 → 86 | 378266 → 29196 | 26.60 → 4.69 | -82.4% |
| tab_rail/stage_scene_diff_unchanged | 94 → 86 | 34920 → 29196 | 6.95 → 4.92 | -29.2% |
| tab_rail/stage_scene_diff_one_modified | 94 → 86 | 34920 → 29196 | 7.44 → 4.93 | -33.7% |
| tab_rail/stage_scene_coalesce | 93 → 89 | 100284 → 56836 | 5.92 → 6.05 | +2.2% |
| command_palette/update_signal | 3938 → 3934 | 1078414 → 776712 | 228.66 → 223.41 | -2.3% |
| command_palette/update_resize | 2836 → 3115 | 1106868 → 854012 | 163.84 → 174.41 | +6.5% |
| command_palette/update_hover | 16 → 16 | 2128 → 2128 | 4.58 → 3.39 | -25.9% |
| command_palette/stage_reconcile | 1233 → 813 | 114962 → 99002 | 70.79 → 49.94 | -29.5% |
| command_palette/stage_layout | 1181 → 0 | 94596 → 0 | 66.41 → 5.00 | -92.5% |
| command_palette/stage_paint | 1016 → 133 | 670784 → 47076 | 42.00 → 6.21 | -85.2% |
| command_palette/stage_scene_diff_unchanged | 142 → 133 | 58448 → 47076 | 12.93 → 7.88 | -39.1% |
| command_palette/stage_scene_diff_one_modified | 142 → 133 | 58448 → 47076 | 11.69 → 7.16 | -38.8% |
| command_palette/stage_scene_coalesce | 141 → 136 | 189844 → 90052 | 9.09 → 9.84 | +8.2% |
| dense_form_list/update_signal | 10246 → 3568 | 2658379 → 895682 | 616.69 → 204.43 | -66.8% |
| dense_form_list/update_resize | 6448 → 7259 | 2513402 → 1867882 | 386.82 → 371.24 | -4.0% |
| dense_form_list/update_hover | 10256 → 1491 | 2658804 → 602301 | 606.87 → 125.80 | -79.3% |
| dense_form_list/stage_reconcile | 4159 → 3482 | 430046 → 403258 | 221.15 → 213.84 | -3.3% |
| dense_form_list/stage_layout | 2466 → 0 | 204952 → 0 | 135.88 → 11.70 | -91.4% |
| dense_form_list/stage_paint | 2580 → 361 | 1646454 → 113664 | 108.00 → 16.95 | -84.3% |
| dense_form_list/stage_scene_diff_unchanged | 371 → 361 | 136316 → 113664 | 30.34 → 18.50 | -39.0% |
| dense_form_list/stage_scene_diff_one_modified | 371 → 361 | 136316 → 113664 | 34.12 → 29.77 | -12.8% |
| dense_form_list/stage_scene_coalesce | 371 → 365 | 399828 → 224588 | 24.30 → 25.25 | +3.9% |

Notes:
- `stage_scene_coalesce` allocates 44–53% fewer bytes with the indexed `HashMap` implementation while remaining within ±8% CPU on small N (83–371 items) and eliminating $O(N^2)$ scaling on large deltas.
- `command_palette/update_signal` and `tab_rail/update_signal` subscribe all 24–32 rows to the same shared `Signal` in the synthetic benchmark, so bytes drop (-28% to -37%) while every row legitimately rebuilds; on localized signals (`workspace_chrome/update_signal`, `dense_form_list/update_signal`), CPU drops by 67–90% and allocations drop by 65–90%.

## Out of Scope

- GPU shader, render-pass, or `BackdropFilter` optimizations.
- Changing public `harbor-widget` API types beyond internal representation improvements.
