# Harbor Widget Pipeline Performance Optimization

**Source:** [0083-harbor-widget-pipeline-performance.md](../../spec/0083-harbor-widget-pipeline-performance.md) (GitHub Issue `#376`, parent tracker `#275`, Phase 3 / `M7`)
**Ticket folder:** `.grimoire/ticket/0083-harbor-widget-pipeline-performance/`

## Overview

Deliver repeatable CPU and heap-allocation benchmarks and optimize `harbor-widget`'s reactive rebuild, reconciliation, layout, paint, and scene-diff pipeline while preserving all widget semantics, layout invariants, portal ordering, focus/hit-test behavior, animation control-flow settlement, layered external API, and accessibility modes.

## Delivery Surfaces

- `crates/harbor-widget/Cargo.toml` and `crates/harbor-widget/benches/` (`criterion` and optional `dhat` dev-dependencies, representative UI-tree benchmarks)
- `crates/harbor-widget/src/fiber/arena.rs` (retained `Component` on `Deferred` fibers, dirty-flag/cache metadata)
- `crates/harbor-widget/src/view.rs` and `crates/harbor-widget/src/animation.rs` (per-fiber `ExternalRegistrations` and `AnimationRegistry` ownership/cleanup)
- `crates/harbor-widget/src/runtime.rs`, `crates/harbor-widget/src/signal.rs`, `crates/harbor-widget/src/runtime/event_router.rs` (top-down dirty-subtree rebuild, paint-only invalidation routing, layout/paint pass orchestration)
- `crates/harbor-widget/src/fiber/reconcile.rs` (unkeyed fast path, reduced cloning, per-fiber unmount cleanup)
- `crates/harbor-widget/src/fiber/layout.rs` (clean-subtree layout caching, `LAYOUT_DIRTY` propagation, scratch reuse, reduced `portal_roots` scans)
- `crates/harbor-widget/src/fiber/paint.rs` (single shared `Vec<SceneItem>`, clip push/pop, shared clip storage, `PAINT_DIRTY` subtree caching)
- `crates/harbor-widget/src/scene.rs` (stable-ID `SceneGraph::diff` fast path, $O(N)$ `SceneDelta::coalesce`)

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Baseline CPU and heap-allocation numbers must be captured before mutating rebuild and reconciliation paths so before/after comparisons share one untouched baseline. |
| T0002 | T0003 | Incremental `LAYOUT_DIRTY` propagation and clean-subtree layout caching depend on partial-subtree rebuild semantics and per-fiber ownership/dirty-flag plumbing established in T0002. |
| T0003 | T0004 | Incremental `PAINT_DIRTY` subtree caching and final benchmark/verification closure depend on committed layout invalidation boundaries and clean-subtree reuse from T0003. |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0002, T0003, T0004 | Shared files: `crates/harbor-widget/src/fiber/arena.rs`, `crates/harbor-widget/src/runtime.rs` | Execute sequentially following the dependency chain; keep each ticket's `Fiber` metadata and `Runtime` pass edits minimal and verified by tests before advancing. |
| T0001, T0004 | Shared benchmark harness under `crates/harbor-widget/benches/` | T0001 creates the benchmark scenarios and records baseline output; T0004 re-runs the same scenarios without altering measurement methodology and records final comparison numbers. |

## Recommended Order

1. **T0001** — Establish formal `criterion` (+ optional `dhat`) microbenchmarks and record baseline CPU + allocation numbers.
2. **T0002** — Implement partial-subtree reactive rebuild, per-fiber `ExternalRegistrations`/`AnimationRegistry` ownership, paint-only invalidation routing, and allocation-lean reconciliation.
3. **T0003** — Implement `LAYOUT_DIRTY` propagation, clean-subtree layout caching, pass scratch reuse, and redundant `portal_roots` scan elimination.
4. **T0004** — Implement single-buffer paint, clip push/pop + shared clip storage, `PAINT_DIRTY` subtree caching, fast-path `SceneGraph::diff`, $O(N)$ `SceneDelta::coalesce`, final before/after benchmark recording, and full verification gates.

No parallel execution candidates are recommended because T0002–T0004 sequentially share `fiber/arena.rs` and `runtime.rs` and build on each prior stage's invalidation contract.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-pipeline-microbenchmarks-and-baseline.md](./T0001-pipeline-microbenchmarks-and-baseline.md) | Repeatable `criterion` (and optional `dhat`) benchmarks and baseline CPU/allocation numbers |
| T0002 | [T0002-partial-subtree-rebuild-and-reconcile-allocations.md](./T0002-partial-subtree-rebuild-and-reconcile-allocations.md) | Partial-subtree reactive rebuild, per-fiber external/animation ownership, and unkeyed reconcile fast path |
| T0003 | [T0003-incremental-layout-caching-and-scratch-reuse.md](./T0003-incremental-layout-caching-and-scratch-reuse.md) | Incremental `LAYOUT_DIRTY` propagation, clean-subtree layout cache, and scratch/portal-scan reuse |
| T0004 | [T0004-incremental-paint-scene-diff-and-final-verification.md](./T0004-incremental-paint-scene-diff-and-final-verification.md) | Incremental paint caching, fast scene diff/`coalesce`, final before/after benchmarks, and full gates |
