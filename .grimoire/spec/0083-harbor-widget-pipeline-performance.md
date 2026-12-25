# Harbor Widget Pipeline Performance Optimization

**Spec ID:** 0083
**Status:** Draft
**Date:** 2026-12-24
**Sources:** GitHub Issue `#376` (*Optimize harbor-widget layout, reconciliation, and paint pipeline performance*, parent tracker `#275`, Phase 3 / `M7`); settled decisions from the `/grimoire-refine` session on 2026-12-24.

## Requirements

1. **Repeatable CPU and heap-allocation microbenchmarks.**
   Provide formal benchmarks under `crates/harbor-widget/benches/` using `criterion` (and optional `dhat` for heap-allocation profiling/counting) as dev-dependencies covering reconciliation, layout, paint, scene diffing, and end-to-end `Runtime::update` across representative UI trees: workspace chrome, tab rail, command palette, and dense form/list layouts. Record repeatable before/after CPU latency and heap-allocation measurements.

2. **Partial-subtree reactive rebuild.**
   `Runtime::flush_pending_work` must consume the dirty `FiberId` set from `take_dirty(self.runtime_id)` and rebuild only the minimal set of dirty `Deferred` subtrees (top-down ancestor deduplication), retaining each `Deferred` fiber's `Arc<dyn Component>` so it can be re-materialized without calling `rebuild_root`.
   - `ExternalRegistrations` (`draws`, `schedules`, `ime`) and `AnimationRegistry` tracks must be owned/indexed per fiber so rebuilding a subtree replaces only that subtree's registrations and unmounting removes only the unmounted fibers' entries without perturbing live siblings.
   - Paint-only invalidations (such as `EventCtx::needs_paint` and focused animation ticks) must bypass component rebuild and layout when geometry and tree structure are unchanged.

3. **Allocation-lean reconciliation.**
   `reconcile_children_with_externals` in `crates/harbor-widget/src/fiber/reconcile.rs` must take an unkeyed fast path that avoids allocating `HashMap`, `HashSet`, and `Vec<Option<Key>>` when neither previous nor incoming children carry reconciliation keys. Eliminate unnecessary per-node `fiber.children.clone()` in `reconcile_concrete_fiber`. Preserve `ReconcileDiagnostic::DuplicateSiblingKey` ordering, fail-closed duplicate-key matching, and `Theme` inheritance.

4. **Incremental layout caching and scratch-buffer reuse.**
   Wire `DirtyFlags::LAYOUT_DIRTY` ancestor propagation and clean-subtree layout caching in `crates/harbor-widget/src/fiber/layout.rs` (and `Runtime::layout_and_paint`) so subtrees with unchanged constraints and inputs are reused across frames. Reuse scratch buffers across passes to reduce per-node `HashSet`, `Vec`, and `Rc` allocation churn, and avoid redundant full-tree `portal_roots` scans across layout and paint. Preserve atomic geometry commit, the `8 × reachable_nodes` work-budget invariant, `LayoutError` / `LayoutDiagnostic` semantics, `post_layout` and `layout_changed_callback` deduplication, and root-extent portal overlay measurement.

5. **Incremental paint caching and scene-diff efficiency.**
   Update `crates/harbor-widget/src/fiber/paint.rs` to accumulate into a single shared `Vec<SceneItem>`, manage clips via push/pop without per-node `fiber.children.clone()` or redundant `inherited_clips.to_vec()`, use shared clip storage across emitted items, and cache clean subtrees gated by `DirtyFlags::PAINT_DIRTY` while preserving exact `paint_order` and stable `scene_item_slots` / `after_scene_item_slots` IDs. Update `crates/harbor-widget/src/scene.rs` with a fast path in `SceneGraph::diff` when items already carry stable non-zero IDs and $O(N)$ `SceneDelta::coalesce`.

6. **Semantic preservation and quality gates.**
   Preserve all widget semantics, layout diagnostics and work-budget invariants, portal ordering, hit-testing/focus behavior, external draw/schedule/IME contracts, animation control-flow settlement ([ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md)), the layered external API boundary ([ADR 0140](../adr/0140-harbor-widget-layered-external-api-design.md)), and accessibility modes (`high-contrast`, `reduced_transparency`, `reduced_motion`; [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)). All workspace tests, the WARP GPU test suite, `scripts/dev/check_quick.ps1`, and `cargo clippy --all-targets --all-features -- -D warnings` must pass.

## Solution

Keep the existing `harbor-widget` layered external API ([ADR 0140](../adr/0140-harbor-widget-layered-external-api-design.md)) intact while refactoring internal scheduling and pass execution inside `crates/harbor-widget/src/`:

1. **Benchmark harness (`benches/`).** Add `criterion` (and optional `dhat` feature/harness) to `crates/harbor-widget/Cargo.toml` `[dev-dependencies]` and build deterministic synthetic trees matching workspace chrome, tab rail, command palette, and dense form/list layouts so every optimization ticket is evaluated against the same baseline.
2. **Per-fiber ownership and dirty-subtree rebuild.** Store the source `Arc<dyn Component>` on `Deferred` fibers in `fiber/arena.rs`. Index `ExternalRegistrations` (`draws`, `schedules`, `ime`) and `AnimationRegistry` tracks by owning `FiberId` (collecting/replacing per-fiber and cleaning up on `unmount_fiber`). Update `Runtime::flush_pending_work` to deduplicate dirty fibers top-down (skipping descendants of already-selected dirty ancestors) and route paint-only invalidations directly to `run_paint_pass` rather than `mark_dirty_for(root_id)`.
3. **Unkeyed reconciliation fast path.** In `fiber/reconcile.rs`, scan for keys before allocating keyed lookup maps/sets; handle purely unkeyed sibling lists positionally without `HashMap`/`HashSet`/`Vec<Option<Key>>`, and avoid cloning `fiber.children` when taking ownership or iterating safely.
4. **Incremental layout pass.** Propagate `DirtyFlags::LAYOUT_DIRTY` from modified subtrees to ancestors, cache subtree measurement results keyed by `(BoxConstraints, provisional)` when clean, reuse pass-level scratch storage (`active`, traversal stacks, child-slot buffers), and collect portal roots once per tree change or pass rather than repeatedly scanning the full fiber arena.
5. **Incremental paint and scene diff.** Thread one `&mut Vec<SceneItem>` and one push/pop clip stack through `paint_fiber_with_clips`, share clip slices/buffers across items produced under the same clip stack, and skip repainting clean subtrees by reusing cached items (rebasing `paint_order` when preceding sibling item counts change) while keeping `scene_item_slots` / `after_scene_item_slots` stable. Optimize `SceneGraph::diff` to avoid allocating temporary lookup maps/sets when incoming items already have stable non-zero IDs, and replace linear `.find()`/`.position()` scans in `SceneDelta::coalesce` with an indexed map for $O(N)$ merging.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Fiber metadata & dirty flags (`fiber/arena.rs`) | `Runtime`, `reconcile`, `layout`, `paint` | `DirtyFlags` (`BUILD_DIRTY`, `LAYOUT_DIRTY`, `PAINT_DIRTY`, `HIT_TEST_DIRTY`) and retained `Arc<dyn Component>` for `Deferred` fibers | Generation-checked per-fiber ownership, clean-state gates, and retained rebuild input |
| Per-fiber side-channel registries (`view.rs`, `animation.rs`, `runtime.rs`) | `BuildCx` / `reconcile` → `Runtime` | Owning `FiberId` attached during deferred build and notified on unmount | Subtree-scoped replacement and teardown of external draws, schedules, IME providers, and animation tracks without disturbing live siblings |
| Reactive scheduler (`runtime.rs`, `signal.rs`, `runtime/event_router.rs`) | Signals & input events → rebuild / layout / paint | Dirty `FiberId` queue (`take_dirty`) and distinct invalidation kind (build vs layout vs paint-only) | Minimal top-down dirty-subtree rebuild; paint-only events bypass rebuild and layout |
| Reconciliation (`fiber/reconcile.rs`) | `Runtime` → `FiberArena` | Previous child IDs and incoming `View` list | Unkeyed zero-map fast path; preserved `DuplicateSiblingKey` diagnostics, fail-closed key matching, and `Theme` inheritance |
| Layout (`fiber/layout.rs`) | `Runtime::layout_and_paint` → `FiberArena` | Root constraints, `TextMetrics`, and `LAYOUT_DIRTY` state | Clean-subtree reuse, scratch-buffer reuse, single atomic commit, `8 × reachable_nodes` budget, and portal overlay measurement |
| Paint & Scene (`fiber/paint.rs`, `scene.rs`) | `Runtime::run_paint_pass` → `SceneGraph` / `SceneDelta` | Committed layout rects, `PAINT_DIRTY` state, and clip hierarchy | Single-buffer traversal, shared clip storage, clean-subtree reuse with stable IDs and exact `paint_order`, fast-path diff, and $O(N)$ `coalesce` |
| Microbenchmarks (`crates/harbor-widget/benches/`) | `criterion` / optional `dhat` → `harbor-widget` pipeline | Deterministic representative UI trees (workspace chrome, tab rail, command palette, dense form/list) | Repeatable before/after CPU latency and heap-allocation measurements |

## End-to-End Tests

### Localized signal update rebuilds only the subscribed subtree
- **Given:** A mounted tree with a subscribed child `Deferred` component and sibling subtrees that own external draw/schedule/IME registrations, an active animation track, and focus state.
- **When:** The child component's `Signal` changes and `Runtime::update` runs.
- **Then:** Only the dirty `Deferred` subtree (and any required dirty ancestors) rebuilds; sibling external draws, schedules, IME providers, animation tracks, and focus remain intact and un-rebuilt; unmounting a branch removes only that branch's registrations.

### Hover, focus, and paint-only events skip rebuild and layout
- **Given:** A mounted, laid-out tree with stable scene item IDs.
- **When:** A pointer hover/event produces a paint-only invalidation (e.g., `EventCtx::needs_paint`) or a focused animation requests a repaint tick without changing structure or geometry.
- **Then:** Neither component rebuild nor full layout executes; the emitted `SceneItem`s preserve their prior `scene_item_slots` / `after_scene_item_slots` IDs and exact `paint_order`, and `SceneGraph::diff` reports only the changed items.

### Viewport resize skips component rebuild and preserves portal and callback contracts
- **Given:** A mounted tree containing a `Portal` overlay and a node with `layout_changed_callback`.
- **When:** `Runtime::set_viewport` changes size and `Runtime::update` runs, followed by a second update at the same size.
- **Then:** Components are not rebuilt; the `Portal` overlay is measured against the root extent rather than its declaring parent's constraints; `layout_changed_callback` fires once for the new rect and is deduplicated when unchanged.

### Reconciliation and layout failure invariants hold under fast paths
- **Given:** Sibling lists containing duplicate keys and trees exercising recursive measurement or exceeding the `8 × reachable_nodes` layout work budget.
- **When:** Reconciliation and layout execute.
- **Then:** Duplicate keys emit `ReconcileDiagnostic::DuplicateSiblingKey` in first-occurrence order and fail closed without reusing fibers; layout errors return the expected `LayoutError`, retain prior committed geometry (or zero fallback on initial layout), and remain atomic.

### Repeatable benchmark capture across all representative UI topologies
- **Given:** The `crates/harbor-widget/benches/` suite built against baseline and optimized revisions.
- **When:** `criterion` (and optional `dhat` allocation mode) runs across workspace chrome, tab rail, command palette, and dense form/list trees.
- **Then:** Comparable before/after CPU latency and heap-allocation measurements are produced for reconciliation, layout, paint, scene diffing, and end-to-end `Runtime::update`.

## Decisions

- **Choice:** Include partial-subtree reactive rebuild in scope, moving `ExternalRegistrations` and `AnimationRegistry` to per-fiber ownership/lifecycle.
  - **Reason/source:** User decision in `/grimoire-refine` (2026-12-24). Eliminates the current full-tree `rebuild_root` bottleneck in `Runtime::flush_pending_work` while preserving [ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md) animation control-flow semantics and existing external handler contracts.
- **Choice:** Use formal `crates/harbor-widget/benches/` with `criterion` (and optional `dhat`) as dev-dependencies for CPU and heap-allocation measurement.
  - **Reason/source:** User decision in `/grimoire-refine` (2026-12-24), fulfilling Issue `#376`'s requirement for repeatable CPU and allocation microbenchmarks.
- **Choice:** Deliver via `Spec → slice` across 4 sequenced tickets (`T0001`–`T0004`).
  - **Reason/source:** User decision in `/grimoire-refine` (2026-12-24). Separates baseline benchmarking, rebuild/reconcile ownership changes, incremental layout, and incremental paint/scene diff + final verification into independently verifiable units.
- **Choice:** Do not prescribe hard numeric latency or allocation targets in this spec.
  - **Reason/source:** Issue `#376` requires recording before/after CPU and allocation numbers without specifying fixed numeric thresholds.

## Test Plan

- **Benchmarks:** `cargo bench -p harbor-widget` (plus optional `dhat` heap-allocation run) before (`T0001`) and after (`T0004`), recorded with hardware/build-profile context.
- **Unit & integration tests:** `cargo test --workspace` (including focused tests in `crates/harbor-widget/src/fiber/`, `runtime/`, `scene.rs`, and `harbor-app-ui`).
- **GPU tests (WARP):** `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`.
- **Quick local gate & lint:** `pwsh -NoProfile -File scripts/dev/check_quick.ps1` and `cargo clippy --all-targets --all-features -- -D warnings`.

## Out of Scope

- GPU shader, render-pass, or `BackdropFilter` liquid-glass optimization (tracked separately via `examples/glass_chrome_bench.rs`).
- `harbor-terminal` VT parsing, screen storage, or reflow performance.
- Public API redesign of `harbor-widget` outside the established layered API ([ADR 0140](../adr/0140-harbor-widget-layered-external-api-design.md)).
- Visual, interaction, focus, or accessibility behavior changes (`high-contrast`, `reduced_transparency`, `reduced_motion`).
- Production Rust code changes within this `/grimoire-refine` turn (execution happens via the ticket set).
