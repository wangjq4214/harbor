# Shared Application Glass Presets with Local Overrides

**Status:** Accepted
**Date:** 2026-10-19
**Related:** [ADR 0069](./0069-command-palette-source-aware-availability-and-focus.md), [ADR 0076](./0076-native-liquid-glass-material-port.md).

## Context

Search and the command palette both overlay terminal content, where translucent paint alone lets high-contrast terminal text reduce readability. Harbor needed one shared material recipe without duplicating presets or exposing visual shader knobs in user TOML configuration.

## Decision

- Search, the command palette, notifications, and overlays share application-owned code-level `GlassAppearance` defaults in `harbor-app-ui`, with per-consumer overrides for selected parameters (unspecified fields inherit defaults). This is code-level configuration, not TOML user settings.
- Use widget-owned local backdrop filtering (`BackdropFilter` / liquid-glass material) rather than translucent fills alone, keeping foreground text sharp and embedded input surfaces visibly distinguishable from their surrounding panel.

## Consequences

- Shared glass presets can be tuned centrally while allowing intentional per-surface variation without expanding `config.toml`.
