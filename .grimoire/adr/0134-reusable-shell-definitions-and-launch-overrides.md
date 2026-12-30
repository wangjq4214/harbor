# Reusable Shell Definitions and Launch Overrides

**Status:** Active
**Date:** 2026-12-23
**Applies to:** `crates/harbor-config/src/shells.rs`, `crates/harbor-config/src/profiles.rs`, `crates/harbor-config/src/parse.rs`, `crates/harbor-config/src/parse/shell.rs`
**Enforced by:** `crates/harbor-config/tests/shells.rs`, `crates/harbor-config/tests/profiles.rs`, `crates/harbor-config/tests/live_candidates.rs`
**Revisit when:** [shells.<id>] becomes directly launchable in Profile Chooser or permits shell-to-shell chaining.
**Extends:** [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md), [ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md).
**Note (2026-12-30):** `ShellLaunchPolicy`, `resolve_shell_launch`, and `parse_shell` moved from `crates/harbor-config/src/parse.rs` into `crates/harbor-config/src/parse/shell.rs` (re-exported from `parse.rs`).

## Context

GitHub Issue [#290](https://github.com/wangjq4214/harbor/issues/290) (Parent tracker: [#275](https://github.com/wangjq4214/harbor/issues/275)) calls for decoupling reusable shell definitions from launch configurations in `config.toml`.

Currently:
- `[shell]` defines `program`, `args`, `environment`, and `directory` for default launches (`crates/harbor-config/src/lib.rs`).
- `[profiles.<id>]` defines independent launch recipes (`crates/harbor-config/src/profiles.rs`) that explicitly forbid inheriting from `[shell]` or other profiles and require `program` on every entry ([ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md)).
- Users maintaining multiple profiles over the same shell binary must duplicate `program`, baseline `args`, and shared `environment` entries across every profile.

We need reusable shell definitions without violating profile-to-profile independence, Harbor's non-mutating configuration policy, atomic live-reload validation ([ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md)), or fail-visible named launches ([ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md)).

## Decision

1. **Dedicated `[shells.<id>]` catalog:**
   - Add a top-level `[shells.<id>]` table keyed by `ShellId` (same identifier grammar as `ProfileId`: nonempty ASCII `[A-Za-z0-9_-]+`).
   - Allow only `program` (required, nonempty trimmed string without NUL), `args` (optional array of strings without NUL, default `[]`), and `environment` (optional literal string-to-string table following [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md): nonempty key without `=` or NUL, no NUL in values, case-insensitive duplicate rejection on Windows, protected `TERM=xterm-256color`, empty string = empty value rather than deletion).
   - Forbid `directory` on `[shells.<id>]` (directories belong strictly to launch configurations) and forbid shell-to-shell chaining (`shell`). Reject any unknown or unsupported key inside `[shells.<id>]` as an error, matching `[profiles.<id>]`.

2. **Explicit opt-in reference via `shell = "<id>"`:**
   - Allow `[shell]` and `[profiles.<id>]` to reference a catalog entry via `shell = "<id>"`.
   - `shell` and `program` are mutually exclusive within a launch configuration (setting both is a validation error). `[profiles.<id>]` requires exactly one of `shell` or `program`; `[shell]` may omit both to preserve platform default fallback (`pwsh → powershell → COMSPEC/cmd`).
   - Named profiles remain independent of `[shell]` and other profiles—only explicit references to `[shells.<id>]` are permitted.
   - `[profiles.<id>.project]` (Quick Save project presets, [ADR 0110](./0110-last-recognized-agent-launch-with-original-arguments.md)) forbids `shell` and `extra_args`. Quick Save (`append_profile`) continues writing self-contained standalone `[profiles.saved-N]` entries and validates cleanly alongside `[shells.<id>]`.

3. **Explicit argument override/append and environment merging:**
   - When a launch configuration sets `shell = "<id>"`:
     - Omitting both `args` and `extra_args` uses `shells.<id>.args` verbatim.
     - Setting `args = [...]` completely replaces `shells.<id>.args` (`args = []` clears default arguments).
     - Setting `extra_args = [...]` appends after `shells.<id>.args` (`[...shell.args, ...extra_args]`).
     - Setting both `args` and `extra_args` is a validation error.
   - Setting `extra_args` without `shell = "<id>"` is a validation error.
   - Launch-level `environment` extends and overrides `shells.<id>.environment`. On Windows, cross-layer key matching is case-insensitive (`environment_names_equal`): the launch-level key spelling and value replace the shell-level key so no case-variant duplicates remain; non-Windows uses exact key matching. Single-layer duplicate rejection and protected `TERM=xterm-256color` apply to each layer, and `""` overrides to an empty string rather than deleting.
   - Directory resolution, tilde expansion, and fallback precedence stay unchanged on launch configurations ([ADR 0122](./0122-home-directory-launch-fallback-and-tilde-expansion.md), [ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](./0128-osc99-working-directory-and-active-pane-inheritance.md)).

4. **Startup recovery, atomic live reload, and execution policy:**
   - Manual and watched live reloads reject the entire candidate atomically on any invalid `[shells.<id>]` or unknown/invalid `shell = "<id>"` reference, retaining previously accepted settings and stripping startup recovery suffixes from `CandidateError`.
   - At startup: invalid `[shells.<id>]` entries are excluded with error diagnostics; `[profiles.<id>]` entries referencing an unknown or unavailable shell become unavailable with error diagnostics (never partially recovered); `[shell]` referencing an unknown or unavailable shell emits an error diagnostic and recovers executable/arguments to platform defaults (`program = None`, `args = []`) while retaining other valid `[shell]` fields (`directory`, `environment`); `[shell]` with conflicting `args` + `extra_args` or standalone `extra_args` emits an error diagnostic and recovers safely.
   - Resolved `[shell]` retains `ExecutablePolicy::LegacyFallback`; resolved `[profiles.<id>]` retains `ExecutablePolicy::Strict` ([ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md)).
   - Diagnostics remain secret-free (may name shell IDs, profile IDs, field names, or environment key names, never environment values or raw TOML snippets).

5. **Catalog-only UI/IPC boundary:**
   - `[shells.<id>]` is purely a reusable definition catalog and is **not** exposed directly as standalone entries in the Profile Chooser (`PaletteLevel::Profiles`).
   - Profile Chooser (`New from profile…` / `New session from profile…`) continues listing resolved `[profiles.<id>]` entries (including profiles referencing `shell = "<id>"`) via existing `ConfigUpdateDto.profiles`, requiring no `harbor-ipc` protocol version bump or UI chooser redesign.

## Alternatives Rejected

- **Exposing `[shells.<id>]` directly as launchable entries in the Profile Chooser:** Rejected to avoid `harbor-ipc` protocol churn, optional display-`name` metadata conflation, and duplicate chooser semantics; `[profiles.<id>]` remains the user-facing launch catalog.
- **Allowing `directory` on `[shells.<id>]` or shell-to-shell chaining:** Rejected to avoid cycle detection and ambiguous multi-tier directory precedence alongside tab group `default_directory`, `OSC 9;9`, and `OSC 7`.
- **Allowing `shell` + `program` or `args` + `extra_args` together, or introducing `args_mode`:** Rejected as ambiguous and error-prone compared to mutually exclusive `program`/`shell` and `args`/`extra_args`.
- **Switching `[shell]` referencing `[shells.<id>]` to `ExecutablePolicy::Strict`:** Rejected to preserve existing `[shell]` startup and fallback expectations.

## Consequences

- Users can define each shell once in `[shells.<id>]` and reuse it cleanly across `[shell]` and `[profiles.<id>]` with zero breaking changes to existing standalone configs, Quick Save, `harbor-ipc`, or `workspace-state.json` cold-start restoration.
- Invalid references fail loudly on live reload and recover predictably at startup without leaking environment values or partially recovering broken profiles.
- Directly launching `[shells.<id>]` from the Profile Chooser or teaching Quick Save to emit `shell = "<id>"` references requires a deliberate follow-up design.
