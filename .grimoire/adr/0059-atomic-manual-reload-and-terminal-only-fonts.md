# Atomic Manual Reload and Terminal-Only Fonts

**Status:** Active
**Date:** 2026-10-14
**Applies to:** `crates/harbor-config/src/parse.rs`, `crates/harbor-config/src/parse/sections.rs`, `crates/harbor-server/src/workspace/config.rs`, `crates/harbor-terminal/src/configuration.rs`
**Enforced by:** `crates/harbor-config/tests/live_candidates.rs`, `crates/harbor-server/src/workspace/tests.rs`
**Revisit when:** Live configuration reload permits partial candidate acceptance or alters OSC baseline-plus-override precedence.
**Supersedes in part:** [ADR 0053](./0053-bounded-session-osc-palette-policy.md) (advances the reset baseline on successful reload while preserving explicit OSC RGB overrides).
**Superseded in part by:** [ADR 0063](./0063-root-composable-escape-and-quiet-configuration-notices.md) (quiet notification policy for absent files and routine reloads).
**Superseded in part by:** [ADR 0142](./0142-independent-terminal-and-ui-font-fallback-chains.md) (replaces the terminal-only font restriction with independent `[font]` and `[font.ui]` font configuration, fallback chains, and live reload).
**Amended in part by:** [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md) (client-server reload split: `harbor-server` applies `clipboard.osc52_write` live on reload and decouples font-metric resize across IPC).
**Note (2026-12-30):** Live config reload (`apply_settings`, `reload_config_from_disk`) moved from `workspace/commands.rs` into `crates/harbor-server/src/workspace/config.rs`, and font section parsing moved into `crates/harbor-config/src/parse/sections.rs` with unchanged atomic validation and OSC baseline behavior.

## Context

Startup configuration uses per-field/palette fallback to recover from malformed TOML, which would silently clobber active settings if reused for live reload. In addition, users expect terminal font changes to apply live without restarting sessions or altering application UI fonts, while handling native PTY resize failures honestly.

## Decision

- **Strict atomic candidate validation:** Validate the complete TOML candidate, keybindings, and font/render resources before committing; reject malformed, invalid, or preparation-failing candidates while retaining accepted settings (never substituting startup defaults).
- **Terminal-only font changes without restart:** Apply font family/size changes only to terminal rendering and grid metrics (preserving widget/chrome fonts per [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md)) across existing and future sessions without restarting PTYs or clearing buffers. Font-driven grid changes use normal bounded resize retention/eviction rather than rejecting reload to preserve old history or adding lossless off-grid backups.
- **Double-failure resize compensation:** If a later session's native PTY resize fails after an earlier session resized, attempt compensating restoration; if compensating PTY resize itself fails, emit an explicit recovery-failed outcome, retain prior accepted settings, resume all paused readers, attempt geometry reconciliation, and identify unrecovered sessions without falsely claiming full restoration or accepting partial config.
- **OSC baseline precedence:** Successful reload advances each session's OSC 10/11/12 and OSC 4 reset baseline while preserving active explicit OSC RGB overrides (alpha follows the latest accepted baseline); OSC 110/111/112 and OSC 104 restore the latest accepted baseline; failed reloads change neither baseline nor overrides.
- **New-session vs. live-reload scope:** Shell launch changes affect future sessions only. *(2026-12-17 correction)* Following the client-server split ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)), `clipboard.osc52_write` applies live to running sessions on reload (`crates/harbor-server/src/workspace/commands.rs`) rather than requiring restart.

## Consequences

- Live reload never silently degrades into defaults and preserves session/PTY continuity across font and palette updates.
