# Incremental layout caching and scratch reuse

**Ticket ID:** T0003
**Source:** [0083-harbor-widget-pipeline-performance.md](../../spec/0083-harbor-widget-pipeline-performance.md) (Issue `#376`)
**Status:** Todo

## Goal

Wire `DirtyFlags::LAYOUT_DIRTY` ancestor propagation and clean-subtree layout caching into `LayoutPass` and `Runtime::layout_and_paint`, reuse scratch buffers across layout passes, and remove redundant full-tree `portal_roots` traversals while preserving every layout correctness and safety invariant.

## Affected Surfaces

- `crates/harbor-widget/src/fiber/arena.rs` (cached layout entry / subtree invalidation state as needed)
- `crates/harbor-widget/src/fiber/layout.rs` (clean-subtree measurement reuse, scratch buffer reuse, portal-root integration)
- `crates/harbor-widget/src/fiber.rs` (`portal_roots` reuse or single-pass collection shared with layout/paint)
- `crates/harbor-widget/src/runtime.rs` (`LAYOUT_DIRTY` propagation, `prepare_text_geometry`, `collect_post_layout`, `layout_and_paint` flag clearing)

## Approach

- Propagate `DirtyFlags::LAYOUT_DIRTY` from rebuilt/resized/invalidated fibers upward to ancestors so clean sibling subtrees retain `LAYOUT_DIRTY == false`.
- Cache measured subtree outputs keyed by `(BoxConstraints, provisional)` when a fiber and its descendants are clean; invalidate conservatively when constraints, `TextMetrics`, scale, or subtree dirty state changes.
- Reuse pass-level scratch allocations (e.g., `active` set, traversal stacks, temporary child/origin buffers) and avoid cloning unchanged child geometry/diagnostic vectors unnecessarily.
- Collect `portal_roots` once per tree change or pass rather than repeatedly scanning the entire arena in both layout and paint.
- Preserve atomic commit semantics (validate the full selected candidate before writing any `layout_rect`), the `8 × reachable_nodes` work budget, `LayoutError` / `LayoutDiagnostic` reporting, root-extent portal overlay measurement, `post_layout`, and `layout_changed_callback` deduplication.

## Dependencies and Coordination

- **Blocked by:** T0002 (depends on partial-subtree rebuild and dirty-flag boundaries).
- **Blocks:** T0004 (paint caching and final verification rely on stable layout dirty boundaries and committed rects).
- **Coordination risks:** Shares `crates/harbor-widget/src/fiber/arena.rs` and `crates/harbor-widget/src/runtime.rs` with T0002 and T0004; keep paint caching and `scene.rs` changes inside T0004.

## Acceptance

- [ ] Clean subtrees with unchanged constraints and inputs are reused across layout passes without re-measuring their descendants.
- [ ] Viewport resize skips component rebuild, re-measures root and `Portal` overlays against root extent, and fires `layout_changed_callback` only when a fiber's committed rect changes.
- [ ] Redundant full-tree `portal_roots` scans between layout and paint are eliminated.
- [ ] All layout safety invariants pass: atomic commit on error, `8 × reachable_nodes` work-budget exhaustion, recursive measurement detection, duplicate/missing placement rejection, stale child handling, and flex parent-data diagnostics.
- [ ] `cargo test -p harbor-widget` and `cargo test -p harbor-app-ui` pass.

## Out of Scope

- Paint traversal caching, clip-stack sharing, and `SceneGraph`/`SceneDelta` diffing (`T0004`).
- Modifying public layout trait contracts outside `harbor-widget` internals.
