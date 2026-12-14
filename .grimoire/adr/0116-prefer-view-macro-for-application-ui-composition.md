# Prefer view! Macro for Application UI Composition

**Status:** Completed
**Date:** 2026-12-14

## Context

`harbor_widget::view!` provides declarative Rust-expression tree construction ([ADR 0032](./0032-view-macro-rust-expression-grammar.md)), unified deferred root and child construction ([ADR 0079](./0079-defer-root-construction-and-unify-content-slot-boundaries.md)), and static/runtime child-cardinality contracts ([ADR 0080](./0080-unify-child-cardinality-and-replacement-semantics.md)).

Application UI composition is currently split across two styles: `workspace.rs` (main root and terminal panel), `tab_rail.rs`, `search_bar.rs` (partially), and `split_authentication.rs` use `view!`, whereas popups and overlays (`disconnect_panel` in `workspace.rs`, `confirmation.rs`, `palette.rs`, `quick_save.rs`, `quick_save/project_review.rs`, `notifications.rs`, and the `Leaf` branch in `pane_layout.rs`) assemble trees with manual `.child()`, `.push_child()`, `View::deferred(...)`, and `.build(cx)` chains. Those manual chains obscure hierarchy and add boilerplate. In addition, `GlassAppearance::panel(cx, child)` takes a pre-built `View`, forcing glass overlays to split into separate `view!` trees.

## Decision

- Establish `harbor_widget::view!` as the default declarative composition form for application UI trees in `harbor-app-ui` and UI view builders in `harbor-app` whenever a view has multi-layer nesting or conditional/looped child lists (`if` / `else` / `for` / `match`).
- Provide an application-owned `WithChildren` (`SingleChild`) glass panel component in `harbor-app-ui::appearance` (keeping glass presets application-owned per [ADR 0064](./0064-widget-and-application-component-ownership.md), [ADR 0066](./0066-widget-local-backdrop-blur-with-application-glass-presets.md), and [ADR 0070](./0070-shared-application-glass-presets-with-local-overrides.md)) so glass overlays can be written as a single cohesive `view!` tree.
- Explicitly allow handwritten builder construction for:
  1. Single-node or single-wrapper helpers (such as leaf wrappers like `review_line`, `review_message`, `review_divider`, and `palette_footer`),
  2. Thin 1–2 layer helpers returning `impl Component` (such as `tab_rail` control helpers), and
  3. Call sites that explicitly require recoverable `Result<_, ChildConstructionError>` handling rather than `view!` construction panics.
- Enforce this convention through documentation and code review without adding an automated CI lint gate.

## Consequences

- Application UI trees stay readable, uniform, and aligned with deferred construction (`IntoChildView`) and `Keyed<C>: WithChildren`, eliminating manual `.build(cx)` and `View::deferred(...)` noise.
- Because `WithChildren::with_children` replaces rather than appends children ([ADR 0080](./0080-unify-child-cardinality-and-replacement-semantics.md)), helpers that pre-populate a container with a child (such as `quick_save::review_block`) must not be used directly as `view!` parent expressions expecting pre-populated children to survive; they should instead compose their heading inside the child block or accept children explicitly.
- Without an automated lint gate, adherence depends on ADR/CONTEXT/AGENTS guidance and review.
