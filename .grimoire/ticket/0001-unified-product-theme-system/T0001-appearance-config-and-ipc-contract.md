# Appearance Configuration and IPC Contract

**Ticket ID:** T0001
**Source:** [Spec 0061](../../spec/0061-unified-product-theme-and-live-appearance-switching.md) (R2, R3; E2, E4), [ADR 0058](../../adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0059](../../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../../adr/0062-watched-reload-and-new-session-launch-settings.md), [ADR 0070](../../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)
**Status:** Todo

## Goal

Define and propagate the `[appearance]` TOML configuration schema across `harbor-config`, `harbor-server`, `harbor-ipc`, and `harbor-app` with startup field recovery, strict atomic manual/watched live reload, and complete isolation from terminal `[colors]`.

## Affected Surfaces

- `crates/harbor-config/src/lib.rs` (new `AppearanceSettings`, preset/mode enum, tri-state accessibility overrides `system` / `true` / `false`, TOML parsing & candidate validation, tests)
- `crates/harbor-ipc/src/protocol.rs` & `crates/harbor-ipc/src/codec.rs` (`ConfigUpdateDto` appearance field + codec round-trip tests)
- `crates/harbor-server/src/workspace.rs`, `crates/harbor-server/src/workspace/commands.rs`, `crates/harbor-server/src/config_watch.rs` (include `[appearance]` in `config_dto` and live reload snapshots)
- `src/remote_session.rs` & `crates/harbor-app/src/workspace.rs` (ingest `ConfigUpdateDto` appearance into workspace UI state without touching terminal palette)

## Approach

- Add `[appearance]` to `harbor_config::Settings` with:
  - Preset/mode (`system` default, `dark`, `light`, `high-contrast`).
  - Accessibility overrides (`reduced_transparency` and `reduced_motion`, supporting `system` default or explicit boolean/override) without exposing any raw shader, blur, refraction, or rim parameters ([ADR 0070](../../adr/0070-shared-application-glass-presets-with-local-overrides.md)).
- Follow Harbor's established startup vs. live-reload split: startup recovers invalid `[appearance]` fields independently with diagnostics, whereas `load_candidate_from_path` / `candidate_from_source` rejects invalid `[appearance]` values atomically so previous settings stay active.
- Extend `ConfigUpdateDto` and its binary/IPC codec cleanly, keeping `[appearance]` independent of `Palette` ([ADR 0058](../../adr/0058-terminal-themes-separate-from-application-appearance.md)).

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0003 (Command Palette override/reload precedence), T0004 (Windows host reconciliation against configured `[appearance]`).
- **Coordination risks:** `ConfigUpdateDto` changes require updating IPC codec and test fixtures (`crates/harbor-ipc/tests/`, `src/ipc_client/tests.rs`).

## Acceptance

- [ ] `harbor-config` parses `[appearance]` defaults (`system` mode, `system` accessibility), accepts all valid values, recovers invalid fields independently on startup, and rejects invalid candidates atomically on reload.
- [ ] `harbor-config` rejects or warns appropriately on unknown/invalid `[appearance]` values without altering `[colors]` (`Palette`) or exposing shader knobs.
- [ ] `harbor-ipc` round-trips `[appearance]` cleanly in `ConfigUpdateDto` and `harbor-server` publishes updated `[appearance]` on snapshot and manual/watched reload.
- [ ] `cargo test -p harbor-config -p harbor-ipc -p harbor-server` passes.

## Out of Scope

- Visual rendering, theme tokens, or UI widgets (T0002).
- Command Palette commands (T0003) or Win32 accessibility queries (T0004).
- Terminal color-scheme presets ([ADR 0058](../../adr/0058-terminal-themes-separate-from-application-appearance.md)).
