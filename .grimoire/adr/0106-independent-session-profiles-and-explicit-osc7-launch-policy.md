# Independent Session Profiles and Explicit OSC 7 Launch Policy

**Status:** Active
**Date:** 2026-11-02
**Applies to:** `crates/harbor-config/src/profiles.rs`, `crates/harbor-app/src/profiles.rs`, `crates/harbor-server/src/workspace/launch.rs`
**Enforced by:** `crates/harbor-config/tests/profiles.rs`, `crates/harbor-server/src/workspace/tests.rs`
**Revisit when:** Named profiles begin inheriting global [shell] implicitly or fall back silently on executable failure.
**Extends:** [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md).
**Extended by:** [ADR 0122](./0122-home-directory-launch-fallback-and-tilde-expansion.md) (home-directory final fallback and tilde expansion for `[profiles.*].directory`), [ADR 0134](./0134-reusable-shell-definitions-and-launch-overrides.md) (explicit `shell = "<id>"` references to `[shells.<id>]` with `args`/`extra_args` and environment merging while preserving profile independence from `[shell]` and other profiles), [ADR 0135](./0135-controlled-local-reparse-point-validation-and-path-semantics.md) (controlled local reparse-point validation, TOCTOU-safe handle verification, and canonical-vs-logical path semantics), [ADR 0136](./0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md) (Named Profile split inheritance preserving `ExecutablePolicy::Strict` and `profile_id`).

## Context

Named session profiles need predictable launch semantics without silently inheriting global `[shell]` overrides or implicitly falling back to a different executable when a chosen profile fails. In addition, OSC 7 directory metadata (`file://...`) is untrusted terminal metadata and must not drive filesystem side effects during parsing.

## Decision

- **Independent profiles, fail-visible:** Named profiles carry stable identity, display name, executable, argument array, optional directory, and environment overrides with no inheritance from other profiles or legacy `[shell]`. Ordinary startup and `Ctrl+T` retain `[shell]` behavior; if a named profile's executable or configured directory fails at spawn, fail visibly rather than silently launching another shell or directory.
- **Host-owned OSC 7 launch directory precedence:** For named launches, directory selection follows: explicit launch directory → configured profile directory → usable local OSC 7 directory from the source session → Harbor's inherited process directory. Only explicit Host launch policy interprets the URI and verifies local usability (no implicit remote access or process `chdir`).
- **Inherited configuration & command rules:** Named launches reuse centralized command/Host dispatch, literal environment rules, protected `TERM=xterm-256color`, relative-path resolution against the config file, and secret-free diagnostics from [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md).

## Consequences

- Legacy `[shell]` launches remain unaffected while named profiles behave deterministically and safely.
