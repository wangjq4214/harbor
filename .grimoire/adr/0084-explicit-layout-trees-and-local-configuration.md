# Explicit Layout Trees and Local Configuration

**Status:** Active
**Date:** 2026-10-24
**Applies to:** `crates/harbor-widget/src/layout/configuration.rs`, `crates/harbor-widget/src/widgets/`
**Enforced by:** `crates/harbor-widget/tests/fallible_layout.rs`, `crates/harbor-widget/tests/flex_layout.rs`
**Revisit when:** harbor-widget introduces universal ComponentExt layout modifiers or silent numeric clamping.
**Related:** [ADR 0079](./0079-defer-root-construction-and-unify-content-slot-boundaries.md), [ADR 0080](./0080-unify-child-cardinality-and-replacement-semantics.md).

## Context

Harbor needed to decide between Flutter-style explicit layout components versus universal `ComponentExt` modifier chains (padding/size/align/style wrappers), and establish how invalid numeric layout configuration is validated inside and outside `view!`.

## Decision

1. **Explicit layout components, not `ComponentExt` modifiers:** Keep `Padding`, `SizedBox`, `Align`, `DecoratedBox`, `Row`, `Column`, and `Flex` explicit in the declared tree; do not add layout/decoration wrapping methods to `ComponentExt` or a universal `Style`/`Container` wrapper (retain `Keyed` identity and component-local configuration).
2. **`SizedBox` optional single-child & axes:** Support 0 or 1 child (`SingleChild`) with independent optional width/height (distinct from zero or infinity) subordinate to parent `BoxConstraints`.
3. **Shared configuration types:** `Padding`/`Align` share `Insets`; `Align` uses `Alignment2D` (no stretch; `Row`/`Column` retain cross-axis stretch); `Row`/`Column`/`Flex` share local `FlexOptions` rather than a macro property DSL.
4. **Boundary `Result` validation & `view!` final-node auto-unwrap:** Finite, nonnegative individual inputs (gaps, dimensions, `Insets` sides; zero valid; `NaN`/infinity/negative rejected) are validated at component constructors/setters returning `Result`, allowing handwritten recovery rather than silent clamping. Combination overflows (e.g., opposing insets) remain atomic layout errors. Inside `view!`, final root/child node expressions returning `Result` auto-unwrap (`Err` panics with error + source location), preserving lazy branch evaluation without inserting hidden `?` inside arbitrary sub-expressions.

## Consequences

- Layout structure stays visible in `view!` trees, invalid scalar inputs fail loudly at construction without silent zero-clamping, and recoverable `Result` construction remains available outside `view!`.
