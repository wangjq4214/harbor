# Watched Reload and New-Session Launch Settings

**Status:** Active
**Date:** 2026-10-15
**Applies to:** `crates/harbor-server/src/config_watch.rs`, `crates/harbor-config/src/lib.rs`, `crates/harbor-server/src/workspace/launch.rs`
**Enforced by:** `crates/harbor-config/tests/launch_settings.rs`, `crates/harbor-server/src/workspace/tests.rs`
**Revisit when:** Watched reload stops sharing manual reload's atomic validation or [shell] overrides apply retroactively to running PTYs.
**Extends:** [ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md).
**Extended by:** [ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0110](./0110-last-recognized-agent-launch-with-original-arguments.md), [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md) (config watching/reloading runs in `harbor-server`), [ADR 0122](./0122-home-directory-launch-fallback-and-tilde-expansion.md) (home-directory default fallback and tilde expansion for `[shell].directory`), [ADR 0134](./0134-reusable-shell-definitions-and-launch-overrides.md) (`[shells.<id>]` reusable shell catalog, `[shell].shell` reference, and launch-over-shell environment/argument overrides), [ADR 0136](./0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md) (ordinary default-shell splits follow latest accepted `[shell]` after hot reload).

## Context

Automatic configuration watching must share the same strict complete-candidate acceptance boundary as manual reload rather than falling back to startup defaults, and new-session environment/working-directory settings require explicit child-only semantics without mutating Harbor's process-global environment or directory.

## Decision

- **Default-on watched reload:** Automatic file watching is enabled by default (separate from dev-only widget HMR) and triggers the same atomic validation/acceptance transaction (now owned by `harbor-server` per [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)) as manual reload. Debounce/editor replacement must avoid mixed generations; invalid edits retain accepted state and suppress repeated identical error floods; watcher faults stay visible while manual reload remains available.
- **New-session-only launch settings:** Accepted `[shell]` `env` overrides and `working_directory` apply to future spawned children only; running sessions keep their launch configuration and no PTY is restarted.
- **Environment rules:** Configured variables add/override inherited variables (case-insensitive name conflict rejection on Windows; empty string = empty value, not deletion; literal values without interpolation). `TERM=xterm-256color` is protected—attempts to configure a different value reject the candidate. Diagnostics may name offending keys but must not expose values.
- **Launch directory rules:** Support absolute paths and resolve relative paths against the configuration file's directory; omitting retains inherited process directory. Invalid, nonexistent, or non-directory paths reject the reload candidate; if an accepted directory becomes unavailable before spawn, session creation fails visibly rather than falling back.

## Consequences

- Launch settings remain per-child inputs without mutating Harbor's process environment or `chdir`.
