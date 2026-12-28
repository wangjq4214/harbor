# Defer Root Construction and Unify Content Slot Boundaries

**Status:** Active
**Date:** 2026-10-23
**Applies to:** `crates/harbor-widget/src/view.rs`, `crates/harbor-widget/src/fiber/`, `crates/harbor-widget-macros/src/`
**Enforced by:** `crates/harbor-widget/tests/single_child_lifecycle.rs`, `crates/harbor-widget-macros/tests/view_macro_pass.rs`
**Revisit when:** view! reintroduces explicit BuildCx root parameters or stops isolating content-slot Fibers.

## Context

Previously, `view!` macro roots eagerly called `Component::build(cx)` (requiring `view! { cx; root }`) while child components deferred construction via `IntoChildView` until reconciliation assigned their Fiber, and state-driven content slots (e.g., `InteractiveRegion::content`) borrowed the parent component's `BuildCx` hook sequence. That forced callers to track whose `cx` and hook slots applied at each nesting depth.

## Decision

1. **Uniform deferred description protocol:** `view!` takes only the tree description (no `cx` argument) and produces the same `IntoChildView` deferred description at root, child, and content-slot positions; an already-built `View` is also valid as a root.
2. **Runtime-owned root Fiber:** The Runtime mount/reconcile top level allocates the root Fiber and builds the root component with its own `BuildCx`.
3. **Bounded in-place chained deferral:** `Component::build -> View` stays a single description type; if a build returns another deferred description, reconciliation flattens it in place on the same Fiber within a bounded depth (failing loudly if exceeded).
4. **Isolated child-Fiber content slots:** State-driven content slots build inside their own child Fiber with their own hook sequence and `Signal` subscriptions, never borrowing the parent's hooks.

## Alternatives Rejected

- Keeping eager roots or introducing a second root-only description type / macro-unrolled recursion.

## Consequences

- UI helpers can be extracted uniformly without threading `cx` or wrapping regions in dummy containers just to isolate hooks, while preserving single evaluation, sibling order, and children-before-parent construction ordering.
