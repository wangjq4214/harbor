# Widget and Application Component Ownership

**Status:** Active
**Date:** 2026-10-15
**Applies to:** `crates/harbor-widget/src/`, `crates/harbor-app/src/`, `crates/harbor-app-ui/src/`
**Enforced by:** `crates/harbor-widget/tests/component_boundaries.rs`
**Revisit when:** harbor-widget needs to interpret Harbor domain types or harbor-app-ui moves into harbor-widget.
**Related:** [ADR 0057](./0057-widget-vector-icons-without-font-glyphs.md), [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md), [ADR 0063](./0063-root-composable-escape-and-quiet-configuration-notices.md).
**Superseded in part by:** [ADR 0063](./0063-root-composable-escape-and-quiet-configuration-notices.md) (3-second error expiry) and [ADR 0113](./0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md) (dedicated `harbor-app-ui` crate replacing the former thin-entry constraint).

## Context

Harbor needed an explicit ownership boundary between generic reusable widget mechanisms in `harbor-widget` and Harbor-specific product composition/state in the application crates, avoiding leaking domain protocols (confirmation preview protocols, tab state, product glass recipes) into the widget library.

## Decision

1. **Reusable mechanisms live in `harbor-widget`:** Judge widget membership by whether a component's contract makes sense in a non-terminal application without interpreting Harbor business types—not by consumer count or icon names. Layout, decoration, text/icon display, text input, interaction, focus, buttons, scrolling, geometry observation, generic actions/shortcuts, theme provision, `ExternalSurface`, `Portal`, `Signal`, `Store`, and `Dispatcher` belong in `harbor-widget`.
2. **Product composition and confirmation preview belong to the application:** Confirmation overlay UI (`crates/harbor-app-ui/src/confirmation.rs`, per [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md)), terminal embedding, and product appearance presets remain application-owned.
3. **Separate notification presentation from policy:** `harbor-widget` retains `NotificationCard` presentation and local pressed/scroll state; the application owns placement, layout/visual parameters, eligibility, message meaning, deduplication, and dismissal lifecycle.
4. **Organize application UI by responsibility, not under tabs:** Application-wide workspace composition, notifications, keybinding publication, and popups must not be owned as tab-specific state; tabs retain only tab-specific state.
5. **Preserve runtime/domain boundaries:** Generic native winit/wgpu hosting and HMR lifecycle live in `harbor-widget::winit`, while application event-loop, window, and fatal/exit policy stay with the binary/application host. Terminal themes remain distinct from application appearance.

## Consequences

- `harbor-widget` stays domain-agnostic and reusable across non-terminal UIs while Harbor's product policies evolve independently in `harbor-app` / `harbor-app-ui`.
