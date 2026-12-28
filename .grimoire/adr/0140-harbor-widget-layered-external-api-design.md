# Layered External API Design for `harbor-widget`

**Status:** Active
**Date:** 2026-12-24
**Applies to:** `crates/harbor-widget/src/lib.rs`, `crates/harbor-widget/src/prelude.rs`, `crates/harbor-widget/src/style.rs`, `crates/harbor-widget/src/state.rs`, `crates/harbor-widget/src/ext.rs`
**Enforced by:** `crates/harbor-widget/tests/public_contract.rs`, `scripts/docs/check_examples.py`
**Revisit when:** harbor-widget reaches 1.0 semver stability or removes legacy flat widget re-exports.

## Context

`harbor-widget`'s internal runtime architecture (Fiber tree, reconciliation, layout, event routing, GPU scene encoding, and winit host adapter) has clear boundaries, but its public API surface has grown organically without a unified external design contract. Four recurring problems increase caller cognitive cost:

1. **Flat root export surface with leaked internals:** `crates/harbor-widget/src/lib.rs` exposes 21 `pub mod` items and 100+ flat `pub use` re-exports with no `prelude`. High-frequency UI types live deep inside internal-sounding paths (`scene::primitive::Color`, `signal::Signal`, `layout::{Point, Rect, Size}`, `view::Key`, `input::event_ctx::{EventCtx, EventHandled}`), while internal constants (`CONTENT_SLOT_KEY`, `DEFAULT_DRAG_THRESHOLD_DP`, `DEFAULT_SCROLL_LINE_STEP`) sit at the crate root alongside redundant legacy re-exports (`view::SizedBox`).
2. **Flat 48-module `widgets` namespace:** `crates/harbor-widget/src/widgets.rs` mixes layout containers, visual decoration, controls, input/focus primitives, overlays, and external renderer escape hatches in a single alphabetical list. Style/appearance concepts scatter across `scene::primitive`, `paint`, `decoration`, `theme`, and `widgets::backdrop_filter`, creating conceptual coupling (`theme::ControlBackdrop` depends on `widgets::backdrop_filter`).
3. **Fragmented error surface:** The crate exposes 11 separate error types (`LayoutError`, `LayoutConfigError`, `ChildConstructionError`, `DecorationError`, `GradientError`, `ColorConfigError`, `AppearanceError`, `NotificationCardStyleError`, `ClipboardEffectError`, `HostStartupError`, `FrameError`). Builders on the same widget return incompatible error types, forcing excessive `.unwrap()` / `.expect(...)` noise in application UI code.
4. **Inconsistent widget method signatures:** `TextField::padding` accepts `f32` while `Padding`, `Badge`, `Keycap`, and `ShortcutBadge` accept `Insets` (and `Align` uses `insets(Insets)`); `MenuItem::key` duplicates `ComponentExt::keyed`; semantic callbacks omit `&mut EventCtx` while interaction primitives pass it; and `ExternalSurface` requires `Arc`-wrapped callbacks without documenting the Layer 2 sharing rationale.

## Decision

Adopt a structured, pre-1.0 external API contract for `harbor-widget` organized around four rules:

### 1. Three-Tier Layered Facade

Organize the public API by consumer role rather than internal file layout:

- **Layer 1 — UI Authoring:**
  - `prelude`: concise, collision-free everyday authoring imports (`view!`, `Component`, `ComponentExt`, `BuildCx`, `View`, `Key` from `view`, `state::*`, `style::*`, layout geometry/options, animation types, `CursorEffect`/`CursorShape`/`EventCtx`/`EventHandled`/`Modifiers`, and user-facing widgets).
  - `style`: canonical home for colors, paints, gradients, decorations, glass backdrop types, icons, and themes.
  - `state`: canonical home for `Signal`, `Store`, `Dispatcher`, and text editing controllers/values.
  - `layout`, `animation`: existing domain modules.
  - `widgets`: keeps existing flat re-exports for compatibility while adding categorized submodule facades:
    - `widgets::layout` (containers, sizing, flex, stack, split pane, layout observer)
    - `widgets::display` (text label, icon, badge, keycap, decorated box, backdrop filter, separator, theme provider, line-numbered/selectable text)
    - `widgets::controls` (button, icon button, checkbox, disclosure, editable text, text field, form field, menu, segmented control)
    - `widgets::input` (focus, focus scope, interactive region, mouse region, pointer listener, drag recognizer, shortcut map, action handler)
    - `widgets::overlay` (portal, modal overlay/barrier, anchored overlay, tooltip, notification card, scroll view, virtual list)
- **Layer 2 — Custom Widget & External Surface Extension:**
  - `ext`: consolidates `PrimitiveLeaf`, `ExternalSurface`, `ExternalDraw*`, `Primitive`, routed input events (`UiEvent`, `Key`, `Modifiers`, `EventCtx`, `EventHandled`, etc.), `TextMetrics`, `BoxConstraints`, `LayoutDiagnostic`, `LayoutError`, `FrameTarget`, and `Viewport`.
- **Layer 3 — Host & Runtime:**
  - `runtime`, `effects`, and feature-gated `winit`.
- **Engine internals:** `fiber` and low-level `scene`/`renderer` details are excluded from `prelude` and authoring documentation. They remain accessible only as low-level runtime diagnostic seams where existing integration tests and macro UI tests depend on them (e.g., `Runtime::arena()`, `fiber::FiberId`).

Note on `Key` name collision: `prelude` exports `crate::view::Key` (reconciliation key). `crate::input::event::Key` (keyboard key) remains in `input::event` and `ext`.

### 2. Single Canonical Home

Each authoring concept has one canonical import path in documentation and new application code:

- Styling, color, decoration, backdrop material, theme, and icons → `style` (avoid importing `Color` from `scene::primitive` or `BackdropMaterial` from `widgets::backdrop_filter` in UI code).
- Reactive/editing state (`Signal`, `Store`, `Dispatcher`, `TextEditing*`) → `state`.
- Redundant legacy re-exports (such as `view::SizedBox`) are removed.

### 3. Unified `ConfigError` & Ergonomic Value Objects

- Add `ConfigError` (`error::ConfigError`, re-exported from root, `prelude`, and `style`) unifying `LayoutConfigError`, `ColorConfigError`, `DecorationError`, `GradientError`, `AppearanceError`, `ChildConstructionError`, and validated range errors (`Range { field, rule, value }`), with `From` impls for seamless `?` propagation.
- Replace widget-specific duplicate error enums (starting with `NotificationCardStyleError`) with `ConfigError`, preserving clear field-and-rule `Display` output.
- Implement `From<f32> for Insets` (delegating to `Insets::all`) so widget padding/insets setters accept `impl Into<Insets>` and work uniformly with both scalar literals (`6.0`) and structured `Insets` (`Insets::symmetric(12.0, 6.0)`).

### 4. Widget API Checklist

All public widgets follow these conventions:

- **Constructors:** `new()` when no required arguments; `new(core_data)` for a single primary value; named constructors for distinct built-in variants.
- **Padding / insets:** accept `impl Into<Insets>` uniformly (including `TextField::padding`, `Padding::new`, `Align::insets`, `Badge::padding`, `Keycap::padding`, `ShortcutBadge::padding`).
- **Reconciliation keying:** use `ComponentExt::keyed(impl Into<Key>)` uniformly rather than ad-hoc widget `.key(String)` methods (`MenuItem::key` aligns to `.keyed(impl Into<Key>)`).
- **Callbacks:** high-level semantic callbacks (`on_change`, `on_submit`, `on_dismiss`, `on_select`, `on_toggle`) receive domain values without `&mut EventCtx`; low-level interaction primitives (`Button::on_click`, `IconButton::on_click`, `InteractiveRegion`, `MouseRegion`, `PointerListener`) receive `&mut EventCtx`.
- **ExternalSurface:** belongs to Layer 2 `ext`; its `Arc`-wrapped callbacks are intentionally shared across rebuilds and runtime registries rather than converted into fresh per-build closures.

## Consequences

- Application UI files can replace 5–6 fragmented module imports with `harbor_widget::prelude::*` or focused `style` / `state` / `widgets::*` imports.
- Custom leaf and external-surface bridges (such as `Terminal Widget Bridge`) import cleanly from `harbor_widget::ext`.
- Configuration errors compose through `ConfigError` with `?` while preserving existing field/rule error messages and runtime diagnostic tests.
- Existing root re-exports and `fiber`/`scene`/`renderer` modules remain intact where integration tests and `harbor-widget-macros` UI tests rely on them, keeping the migration incremental and low-risk.
- New widgets have an enforceable checklist covering module placement, constructors, `Insets`, keying, and callback signatures.
