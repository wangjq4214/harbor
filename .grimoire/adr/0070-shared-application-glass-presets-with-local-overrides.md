# Shared Application Glass Presets with Local Overrides

**Status:** Active
**Date:** 2026-10-19
**Applies to:** `crates/harbor-app-ui/src/appearance.rs`, `crates/harbor-app-ui/src/appearance/design_system.rs`, `crates/harbor-app-ui/src/appearance/design_system/`
**Enforced by:** `crates/harbor-app-ui/src/workspace/tests/theme_surfaces.rs`
**Revisit when:** Glass shader parameters are exposed as user-configurable TOML settings.
**Related:** [ADR 0069](./0069-command-palette-source-aware-availability-and-focus.md), [ADR 0076](./0076-native-liquid-glass-material-port.md).
**Note (2026-12-30):** `design_system.rs` was split into `design_system/{tokens,theme,controls,tests}.rs` behind the existing `pub(crate)` facade with unchanged glass presets and tokens.

## Context

Search and the command palette both overlay terminal content, where translucent paint alone lets high-contrast terminal text reduce readability. Harbor needed one shared material recipe without duplicating presets or exposing visual shader knobs in user TOML configuration.

## Decision

- Search, the command palette, notifications, and overlays share application-owned code-level `GlassAppearance` defaults in `harbor-app-ui`, with per-consumer overrides for selected parameters (unspecified fields inherit defaults). This is code-level configuration, not TOML user settings.
- Use widget-owned local backdrop filtering (`BackdropFilter` / liquid-glass material) rather than translucent fills alone, keeping foreground text sharp and embedded input surfaces visibly distinguishable from their surrounding panel.

## Consequences

- Shared glass presets can be tuned centrally while allowing intentional per-surface variation without expanding `config.toml`.
