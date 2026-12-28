# Home Directory Launch Fallback and Tilde Expansion

**Status:** Active
**Date:** 2026-12-18
**Applies to:** `crates/harbor-config/src/paths.rs`, `crates/harbor-server/src/workspace/launch.rs`
**Enforced by:** `crates/harbor-config/tests/launch_settings.rs`, `crates/harbor-config/tests/profiles.rs`
**Revisit when:** Default unconfigured launch directories stop resolving to ~ or tilde expansion semantics change.
**Extends:** [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md), [ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md).
**Extended by:** [ADR 0128](./0128-osc99-working-directory-and-active-pane-inheritance.md) (prioritizes validated active-pane CWD over `[shell].directory` on splits and same-group new tabs).

## Context

Under [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md) and [ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), omitting a configured launch directory falls back to Harbor's inherited process working directory (`harbor-server`'s `current_dir()`), which varies depending on how Harbor or its background daemon was started. Additionally, `resolve_directory` in `harbor-config` treats `~` as a literal relative path against `config.toml`'s parent directory, preventing portable home-relative directory configuration such as `directory = "~"` or `directory = "~/projects"`.

## Decision

- **Home directory default fallback:** When no explicit, configured, or usable local OSC 7 launch directory applies, new sessions default to the current user's home directory (`dirs::home_dir()`) across ordinary new tabs, splits without usable OSC 7 metadata, and named profile final fallback (including Portable Distribution Mode). Only if the user home directory cannot be resolved or is unavailable does Harbor fall back to `harbor-server`'s inherited process `current_dir()`.
- **Tilde expansion for shell and profile directories:** `[shell].directory` and `[profiles.<id>].directory` expand leading `~`, `~/...`, and `~\...` against `dirs::home_dir()` before validating existence and directory type under the existing atomic reload/startup rules of [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md). `~user` forms are not expanded. Project preset directories (`[profiles.<id>.project].directory`) are excluded from tilde expansion and keep their existing resolution semantics.
- **Unchanged boundaries:** Relative paths without a leading tilde remain anchored to `config.toml`'s directory. Configured `[shell].directory` continues to take precedence over split OSC 7 inheritance, and Harbor still never mutates its own process `current_dir()`.

## Consequences

- Default launches start predictably in `~` regardless of where `harbor.exe` or `harbor-server.exe` was launched, while splits still inherit usable local OSC 7 directories when `[shell].directory` is omitted.
- Users can write `directory = "~"` or `directory = "~/..."` in `[shell]` and `[profiles.*]` without hardcoding machine-specific absolute paths.
- Existing tests or docs assuming inherited process `current_dir()` as the unconfigured default will need updating when implemented.
