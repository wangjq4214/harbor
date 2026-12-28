# Unify Child Cardinality and Replacement Semantics

**Status:** Active
**Date:** 2026-10-23
**Applies to:** `crates/harbor-widget/src/view.rs`, `crates/harbor-widget/src/widgets/`, `crates/harbor-widget-macros/src/`
**Enforced by:** `crates/harbor-widget/tests/child_construction.rs`, `crates/harbor-widget-macros/tests/ui.rs`
**Revisit when:** Widget cardinality traits (Leaf/SingleChild/MultiChild) or replacement-vs-append rules change.
**Related:** [ADR 0079](./0079-defer-root-construction-and-unify-content-slot-boundaries.md).

## Context

Previously, single-child setters replaced content while `WithChildren` rejected replacement, `Align` accepted multiple children but laid out only the first, and leaves accepted empty child blocks only to reject non-empty ones at runtime. Handwritten builders and `view!` needed one coherent cardinality and replacement contract.

## Decision

1. **Component-owned capabilities:** Classify components via shared traits into `Leaf` (no child slot; `leaf => { ... }` fails to compile, even empty), `SingleChild` (0 or 1 child; `Align` is `SingleChild`), and `MultiChild` (ordered 0+ children) without a macro widget-name whitelist.
2. **Setters replace; named append methods append:** `SingleChild::child(...)` and `MultiChild::children(...)` replace existing staged children; `MultiChild::push_child(...)` and `extend_children(...)` append in order.
3. **A `view!` child block is one replacement:** A macro block replaces the target slot/list (an empty block clears it). `SingleChild` validates the incoming block alone (`a` then `b` in one block is invalid, not last-write-wins).
4. **Static checks where provable; construction panic in `view!`:** Statically invalid cardinalities fail compilation via Rust types; dynamic collections are checked against incoming count at construction (never silently truncated or deferred to layout). Handwritten dynamic callers can recover via `ChildConstructionError`, whereas ordinary `view!` continues returning `View` and panics at construction on dynamic violations (no `try_view!` or `Result` propagation through `Component`/`View`).
5. **Single slot consistency:** `InteractiveRegion::child` and `.content(...)` target the same slot and replace each other, while state-driven content keeps its own child Fiber ([ADR 0079](./0079-defer-root-construction-and-unify-content-slot-boundaries.md)).

## Consequences

- Handwritten builders and `view!` share one replacement/append contract without widget-name whitelists, and empty macro blocks act as explicit clears rather than no-ops.
