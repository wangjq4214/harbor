# Partial-subtree rebuild and reconcile allocations

**Ticket ID:** T0002
**Source:** [0083-harbor-widget-pipeline-performance.md](../../spec/0083-harbor-widget-pipeline-performance.md) (Issue `#376`)
**Status:** Done

## Goal

Replace unconditional full-root rebuilds with partial-subtree reactive rebuild backed by per-fiber `ExternalRegistrations` and `AnimationRegistry` ownership, route paint-only events without triggering rebuilds, and eliminate avoidable per-node allocations on unkeyed reconciliation paths.

## Affected Surfaces

- `crates/harbor-widget/src/fiber/arena.rs` (retain `Arc<dyn Component>` on `Deferred` fibers and any minimal per-fiber bookkeeping)
- `crates/harbor-widget/src/view.rs` (per-fiber `ExternalRegistrations` ownership/indexing)
- `crates/harbor-widget/src/animation.rs` (per-fiber `AnimationRegistry` track ownership, replacement, and cleanup)
- `crates/harbor-widget/src/fiber/reconcile.rs` (rebuild a single `Deferred` fiber in place, clean up per-fiber registrations on unmount, unkeyed sibling fast path, eliminate redundant `fiber.children.clone()`)
- `crates/harbor-widget/src/runtime.rs`, `crates/harbor-widget/src/signal.rs`, `crates/harbor-widget/src/runtime/event_router.rs` (top-down dirty-subtree deduplication in `flush_pending_work`, paint-only invalidation routing without `mark_dirty_for(root_id)`)

## Approach

- Store `Arc<dyn Component>` on `Deferred` fibers during creation/reconciliation so dirty fibers can be re-materialized directly in place.
- Move `ExternalRegistrations` (`draws`, `schedules`, `ime`) and `AnimationRegistry` tracks to per-fiber ownership so rebuilding a subtree replaces only that subtree's registrations and `unmount_fiber` removes only unmounted fibers' entries without perturbing live siblings.
- In `Runtime::flush_pending_work`, deduplicate dirty `FiberId`s top-down (skipping descendants when an ancestor is already scheduled) and rebuild only dirty `Deferred` subtrees; preserve `Theme` inheritance, stale focus/input handle cleanup (`clear_dead_targets`), and animation control-flow settlement ([ADR 0130](../../adr/0130-widget-runtime-driven-animation-api.md)).
- Distinguish paint-only invalidations (e.g., `EventCtx::needs_paint`, focused animation ticks) from build/layout invalidations so hover/repaint events do not mark the root dirty for rebuild.
- In `reconcile_children_with_externals`, detect when neither previous nor incoming children have keys and run a positional fast path without allocating `HashMap`, `HashSet`, or `Vec<Option<Key>>`. Avoid unnecessary `fiber.children.clone()` in `reconcile_concrete_fiber`.

## Dependencies and Coordination

- **Blocked by:** T0001 (baseline benchmark capture).
- **Blocks:** T0003 (`LAYOUT_DIRTY` propagation and clean-subtree layout caching build on partial-subtree rebuild semantics).
- **Coordination risks:** Shares `crates/harbor-widget/src/fiber/arena.rs` and `crates/harbor-widget/src/runtime.rs` with T0003 and T0004. Do not modify layout caching or paint caching in this ticket beyond marking affected flags accurately so downstream tickets have clean boundaries.

## Acceptance

- [x] A localized `Signal` update rebuilds only the subscribed dirty `Deferred` subtree (deduplicated top-down), leaving unrelated sibling subtrees un-rebuilt.
- [x] Rebuilding or unmounting a subtree replaces/removes only that subtree's external draw, schedule, IME, and animation registrations; live sibling registrations, focus, and animation settlement continue working as before.
- [x] Paint-only events (`EventCtx::needs_paint` / focused animation ticks) bypass component rebuild.
- [x] Unkeyed sibling reconciliation avoids `HashMap`, `HashSet`, and `Vec<Option<Key>>` allocations while keyed reconciliation preserves `ReconcileDiagnostic::DuplicateSiblingKey` ordering, fail-closed duplicate-key behavior, and `Theme` inheritance.
- [x] Unit/integration tests cover localized rebuild, sibling external/animation survival, unmount cleanup, paint-only event bypass, and duplicate-key invariants; `cargo test -p harbor-widget` and `cargo test -p harbor-app-ui` pass.

## Out of Scope

- Clean-subtree layout caching and `LayoutPass` scratch reuse (`T0003`).
- Paint caching, clip-stack refactor, and `SceneGraph`/`SceneDelta` optimizations (`T0004`).
