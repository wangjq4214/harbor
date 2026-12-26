# Priority Reusable Liquid Glass Control Suite

**Ticket ID:** T0006
**Source:** [Spec 0089](../../spec/0089-liquid-glass-engine-and-ui-redesign.md) (R5.1), [ADR 0080](../../adr/0080-unify-child-cardinality-and-replacement-semantics.md), [ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0146](../../adr/0146-full-native-liquid-glass-engine-and-compositing.md)
**Status:** Todo

## Goal

Build the priority reusable, `view!`-compatible Liquid Glass widget suite in `harbor-widget`: `GlassSurface`, `GlassButton`, `GlassToolbar`, `GlassTabBar`, `GlassSegmentedControl`, `GlassMenu` / `GlassContextMenu`, and `GlassHighlight`, integrating `GlassGroup` melting, `Auto Tone`, `Flex`/`Drift`/`Lens`/`Morph` physics, keyboard navigation, and accessibility fallbacks.

## Affected Surfaces

- `crates/harbor-widget/src/widgets/glass_surface.rs` (`GlassSurface`, optional `interactive` `Flex` + `Glow`)
- `crates/harbor-widget/src/widgets/glass_button.rs` (`GlassButton`, capsule/rounded variants, press/drag `Flex` + `Glow`)
- `crates/harbor-widget/src/widgets/glass_toolbar.rs` (`GlassToolbar`, `GlassToolbarSpacer`, `GlassToolbarSeparator`, backed by `GlassGroup`)
- `crates/harbor-widget/src/widgets/glass_tab_bar.rs` & `crates/harbor-widget/src/widgets/glass_segmented.rs` (`GlassTabBar`, `GlassSegmentedControl` with drag-lifted `Lens` + `uContent` label magnification/fringe + end-of-bar rubber-banding)
- `crates/harbor-widget/src/widgets/glass_menu.rs` (`GlassMenu`, `GlassContextMenu`, press-drag-release selection, `Morph` liquid opening from trigger/toolbar, in-place submenus, Arrow/Home/End/Escape/type-ahead keyboard navigation)
- `crates/harbor-widget/src/widgets/glass_highlight.rs` (`GlassHighlight` pointer-following sliding highlight capsule)
- `crates/harbor-widget/src/widgets.rs`, `lib.rs`, `prelude.rs`
- `crates/harbor-widget/examples/glass_gallery.rs` (add Reusable Controls showcase section covering all 8 widgets)

## Approach

- Implement all widgets following Harbor's `WithChildren` (`Leaf` / `SingleChild` / `MultiChild`) and `view!` contracts ([ADR 0080](../../adr/0080-unify-child-cardinality-and-replacement-semantics.md), [ADR 0140](../../adr/0140-harbor-widget-layered-external-api-design.md)).
- Wire pointer/drag interactions through `PointerListener` and `DragRecognizer` so `GlassButton` and interactive `GlassSurface` trigger `Flex` + `Glow`; `GlassTabBar` and `GlassSegmentedControl` lift their active pill into a `Lens` when held/dragged; `GlassMenu` supports single-gesture press-slide-release and `Morph` expansion from its trigger (or enclosing toolbar segment); and `GlassHighlight` tracks hovered/focused rows smoothly.
- Ensure every widget obeys `GlassTone` from `Auto Tone` (when eligible), `Theme.reduced_motion`, and opaque/HighContrast theme rendering (zero glass primitives when glass is disabled by style/appearance).

## Dependencies and Coordination

- **Blocked by:** T0002 (`GlassGroup`), T0003 (`Auto Tone`), T0005 (`Flex`, `Drift`, `Lens`, `Morph`).
- **Blocks:** T0007, T0008, T0009.
- **Coordination risks:** Re-exports in `widgets.rs`, `lib.rs`, and `prelude.rs` should stay clean and idiomatic for `harbor-app-ui` `view!` consumers; verify any public API examples with `scripts/docs/check_examples.py` if docs/READMEs are updated.

## Acceptance

- [ ] Widget runtime tests verify `view!` construction, pointer/drag/keyboard interaction, focus behavior, and `reduced_motion` immediate settlement for all 8 widgets (`GlassSurface`, `GlassButton`, `GlassToolbar`, `GlassTabBar`, `GlassSegmentedControl`, `GlassMenu`, `GlassContextMenu`, `GlassHighlight`).
- [ ] `GlassMenu` supports press-slide-release selection, in-place submenu transitions, Escape dismissal, and Arrow/Home/End/type-ahead navigation; `GlassContextMenu` opens on secondary click and stays clamped inside viewport bounds.
- [ ] WARP GPU tests render representative scenes of `GlassToolbar` (`GlassGroup` split by spacer), `GlassSegmentedControl` (lifted `Lens` over labels), `GlassMenu` (mid-`Morph`), and `GlassHighlight` cleanly without visual/clipping artifacts.
- [ ] All widgets degrade cleanly to opaque solid surfaces (emitting `0` glass backdrop primitives) when backdrop/glass is disabled.
- [ ] `cargo run -p harbor-widget --features winit --example glass_gallery` interactively verifies all 8 widgets (`GlassSurface`, `GlassButton`, `GlassToolbar`, `GlassTabBar`, `GlassSegmentedControl`, `GlassMenu`, `GlassContextMenu`, `GlassHighlight`) with pointer/drag/keyboard interaction, `reduced_motion`, and opaque fallback toggles.

## Out of Scope

- `GlassSwitch`, `GlassSlider`, and `GlassPad` (T0009).
- Replacing Harbor's application UI surfaces in `harbor-app-ui` (T0007 / T0008).
