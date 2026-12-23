# Reusable Shell Definitions (`[shells.<id>]`)

**Spec ID:** 0077
**Status:** Implemented
**Date:** 2026-12-23
**Sources:** GitHub Issue [#290](https://github.com/wangjq4214/harbor/issues/290) (Parent tracker: [#275](https://github.com/wangjq4214/harbor/issues/275)), `grimoire-refine` conversation handoff (2026-12-23), [ADR 0134](../adr/0134-reusable-shell-definitions-and-launch-overrides.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md), [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0110](../adr/0110-last-recognized-agent-launch-with-original-arguments.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0122](../adr/0122-home-directory-launch-fallback-and-tilde-expansion.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md); affected surfaces: `crates/harbor-config/src/{lib.rs,parse.rs,profiles.rs,profile_save.rs,tests.rs}`, `crates/harbor-config/tests/`, `crates/harbor-server/src/workspace{,.rs,/session.rs,/restore.rs,/tests.rs}`, `config.example.toml`, `docs/app/configuration.md`, `docs/zh-CN/app/configuration.md`.

## Requirements

1. **`[shells.<id>]` catalog schema and validation:**
   - Recognize top-level `shells` as a valid configuration table.
   - Key each entry by `ShellId` using the same identity rule as `ProfileId`: nonempty ASCII letters, digits, `-`, or `_` (`[A-Za-z0-9_-]+`).
   - Require `shells.<id>` to be a TOML table accepting only:
     - `program` (required): nonempty trimmed string without NUL.
     - `args` (optional, default `[]`): array of strings without NUL.
     - `environment` (optional, default empty): literal string-to-string table obeying [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md) (nonempty key containing neither `=` nor NUL, values without NUL, case-insensitive duplicate rejection on Windows, protected `TERM=xterm-256color`, empty string `""` meaning empty value rather than deletion).
   - Forbid `directory`, forbid shell-to-shell chaining (`shell`), and reject any unknown or unsupported key inside `[shells.<id>]` as an error (matching `[profiles.<id>]`).
   - Emit secret-free diagnostics that may name shell IDs, profile IDs, field names, or environment key names, but never environment values or raw TOML source snippets. Redact `environment` values in `Debug`.

2. **Launch-configuration shell references (`[shell]` and `[profiles.<id>]`):**
   - Allow both `[shell]` and `[profiles.<id>]` to reference a catalog entry via `shell = "<id>"` (nonempty string without NUL matching a valid `ShellId`).
   - Treat `shell` and `program` as mutually exclusive within a launch configuration; specifying both is a validation error.
   - `[profiles.<id>]` requires exactly one of `shell` or `program`. Profiles remain independent of `[shell]` and other profiles—only explicit references to `[shells.<id>]` are permitted.
   - `[shell]` may omit both `shell` and `program` to preserve platform default fallback (`pwsh → powershell → COMSPEC/cmd`).
   - `[profiles.<id>.project]` (Quick Save project presets, [ADR 0110](../adr/0110-last-recognized-agent-launch-with-original-arguments.md)) forbids `shell` and `extra_args`.
   - Preserve full backward compatibility with existing standalone `[shell]` and `[profiles.<id>]` configurations without automatically modifying, migrating, or rewriting user `config.toml` files.

3. **Argument override and append resolution (`args` vs `extra_args`):**
   - When a launch configuration sets `shell = "<id>"`:
     - Both `args` and `extra_args` omitted → use `shells.<id>.args` verbatim.
     - `args = [...]` set → completely replace `shells.<id>.args` (`args = []` clears default arguments).
     - `extra_args = [...]` set → append after `shells.<id>.args` (`[...shell.args, ...extra_args]`).
     - Both `args` and `extra_args` set → validation error.
   - When a launch configuration does **not** set `shell = "<id>"`:
     - Setting `extra_args` is a validation error (there is no referenced shell base argument list to append to).
   - Both `args` and `extra_args` enforce the existing rule: array of strings without NUL.

4. **Directory override and precedence:**
   - Directories remain strictly launch-configuration properties (`[shell].directory`, `[profiles.<id>].directory`); `[shells.<id>]` carries no directory.
   - Existing path resolution, leading `~` / `~/...` / `~\...` expansion, config-file-relative anchoring, and directory existence checks remain unchanged ([ADR 0122](../adr/0122-home-directory-launch-fallback-and-tilde-expansion.md)).
   - Existing named-profile, tab group `default_directory`, `OSC 9;9` / `OSC 7`, and `~` fallback chains remain unchanged ([ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md)).

5. **Environment merging semantics:**
   - When a launch configuration references `shell = "<id>"`, its `environment` overrides and extends `shells.<id>.environment`.
   - On Windows, cross-layer key matching is case-insensitive (`environment_names_equal`): a launch-level entry replaces any case-variant shell-level key using the launch-level key spelling and value so no duplicate keys remain.
   - On non-Windows, cross-layer matching is exact.
   - Single-layer duplicate rejection and protected `TERM=xterm-256color` rules apply to both the shell layer and the launch layer.
   - An empty string (`""`) in the launch layer overrides the shell-layer variable to an empty value rather than deleting it.

6. **Startup recovery, atomic live reload, and execution policy:**
   - **Manual and watched live reload:** Any invalid `[shells.<id>]`, unknown/invalid `shell = "<id>"` reference, `shell` + `program` conflict, `args` + `extra_args` conflict, standalone `extra_args`, or unsupported key rejects the **entire** candidate atomically and retains previously accepted settings. `CandidateError` strips startup-recovery suffixes.
   - **Startup recovery:**
     - An invalid `[shells.<id>]` entry is excluded with an error diagnostic.
     - A `[profiles.<id>]` referencing an unknown or unavailable shell is unavailable with an error diagnostic (never partially recovered into a different recipe).
     - `[shell]` referencing an unknown or unavailable shell emits an error diagnostic and recovers its executable and arguments to platform defaults (`program = None`, `args = []`) while retaining other valid `[shell]` fields (`directory`, `environment`).
     - `[shell]` with conflicting `args` + `extra_args` or standalone `extra_args` emits an error diagnostic and recovers safely (`args = []` when ambiguous/invalid, keeping valid unrelated fields).
   - **Execution policy:**
     - Resolved `[shell]` retains `ExecutablePolicy::LegacyFallback` (matching existing `[shell].program` behavior).
     - Resolved `[profiles.<id>]` retains `ExecutablePolicy::Strict` (per [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md): fail visibly, never silently substitute another shell).

7. **Server launch resolution, Quick Save, Profile Chooser, and Workspace Restore compatibility:**
   - `harbor-server` resolves `ShellCommand` `program`, `args`, `environment`, and `directory` identically from resolved settings across default launches (`default_shell_command`), named launches (`resolve_profile_launch_in_group`), split fallback, and cold-start restoration (`resolve_restored_pane_command`).
   - `[shells.<id>]` entries are **not** exposed directly in the Profile Chooser (`PaletteLevel::Profiles`). `ConfigUpdateDto.profiles` continues carrying resolved `SessionProfile` entries (including profiles backed by `shell = "<id>"`), requiring no `harbor-ipc` protocol version bump or UI chooser redesign.
   - Quick Save (`append_profile`) continues writing self-contained standalone `[profiles.saved-N]` entries, preserves `[shells]` and comments untouched during lossless TOML edits, and validates cleanly via `candidate_from_source` when `[shells.<id>]` is present.
   - Cold-start workspace restoration ([ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md)) consumes resolved `SessionProfile` / `ShellSettings` without modifying `workspace-state.json`.

8. **Documentation and bilingual parity:**
   - Document the `[shells.<id>]` schema, `shell` / `args` / `extra_args` / `environment` merging and precedence rules, startup vs. reload rejection behavior, and examples in `docs/app/configuration.md`, `docs/zh-CN/app/configuration.md` ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)), and `config.example.toml`.

## Solution

Parse `[shells.<id>]` first in `harbor-config` into a validated shell catalog, then resolve `[shell]` and `[profiles.<id>]` references directly into effective `ShellSettings` values during configuration parsing so downstream crates (`harbor-ipc`, `harbor-app`, `harbor-app-ui`, `harbor-server`) consume resolved launch settings without protocol changes or duplicated resolution logic.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Shell catalog & config resolution (`harbor-config`) | `crates/harbor-config/src/{lib.rs,parse.rs,profiles.rs}` (plus optional `shells.rs`) → `harbor-server`, `harbor-ipc` | TOML document containing optional `shells`, `shell`, and `profiles` tables plus config path / home dir | Validated `shells` catalog on `Settings` (for inspection/tests), resolved `ShellSettings` on `settings.shell` and each accepted `SessionProfile`, secret-free diagnostics, startup partial recovery, and atomic `candidate_from_source` rejection (with recovery suffixes stripped) |
| Quick Save compatibility (`harbor-config`) | `crates/harbor-config/src/profile_save.rs` → `harbor-server` | Source TOML containing `[shells.<id>]` + comments and a standalone `SessionProfile` | Lossless edit preserving `[shells]` and comments while emitting a standalone `[profiles.saved-N]` that re-validates via `candidate_from_source` |
| Server launch & restore (`harbor-server`) | `crates/harbor-server/src/workspace{,.rs,/session.rs,/restore.rs}` → `harbor-pty`, `harbor-ipc` | Resolved `Settings` (`shell`, `profiles`), target group, source session / explicit directory | `ShellCommand` with resolved `program`, `args`, `environment`, `directory`, `ExecutablePolicy::LegacyFallback` for `[shell]` vs `Strict` for `[profiles.<id>]`, and unchanged `ConfigUpdateDto.profiles` for Profile Chooser |

## End-to-End Tests

### Reusable shell referenced with default args, `args` replace, and `extra_args` append
- **Given:** A valid `config.toml` defines `[shells.pwsh]` with `program = "pwsh.exe"`, `args = ["-NoLogo"]`, and `environment = { BASE = "1", SHARED = "shell" }`, referenced by `[shell]` (no arg override), `[profiles.append]` (`extra_args = ["-NoProfile"]`), `[profiles.replace]` (`args = ["-Command", "echo hi"]`), and `[profiles.clear]` (`args = []`).
- **When:** `harbor-config` parses the file and `harbor-server` resolves launch commands.
- **Then:** `[shell]` resolves to `pwsh.exe ["-NoLogo"]`, `append` resolves to `pwsh.exe ["-NoLogo", "-NoProfile"]`, `replace` resolves to `pwsh.exe ["-Command", "echo hi"]`, and `clear` resolves to `pwsh.exe []`.

### Cross-layer environment merging and Windows case-insensitive override
- **Given:** `[shells.pwsh.environment]` sets `BASE = "shell"` and `SharedVar = "old"`, and `[profiles.work.environment]` sets `sharedvar = "new"`, `EMPTY = ""`, and `EXTRA = "val"`.
- **When:** Config is parsed on Windows (and non-Windows exact-match behavior is covered).
- **Then:** Resolved profile environment contains `BASE = "shell"`, `EMPTY = ""`, `EXTRA = "val"`, and on Windows a single `sharedvar = "new"` entry (no `SharedVar` duplicate). Protected `TERM` overrides with non-`xterm-256color` values reject either layer, and `Debug` output redacts all values.

### Directory override and precedence with shell-backed profiles
- **Given:** `[shells.pwsh]` omits `directory`; `[profiles.work]` sets `shell = "pwsh"` and `directory = "~/projects"`; `[profiles.inherit_dir]` sets `shell = "pwsh"` without `directory` inside a tab group with `default_directory`.
- **When:** `harbor-server` resolves both profile launches.
- **Then:** `work` resolves to the tilde-expanded directory; `inherit_dir` follows existing precedence (explicit dir → group `default_directory` → usable local `OSC 9;9`/`OSC 7` → `~` → process dir).

### Invalid combinations and schema violations are rejected
- **Given:** Candidate TOML documents testing each invalid case: (a) `shell` + `program` together, (b) `args` + `extra_args` together, (c) `extra_args` without `shell`, (d) unknown `shell = "missing"`, (e) `[shells.bad]` containing `directory`, nested `shell`, missing `program`, or unknown key, (f) invalid `ShellId`, and (g) `[profiles.proj]` with `project` plus `shell` or `extra_args`.
- **When:** Evaluated via `candidate_from_source` (live reload).
- **Then:** Every candidate is rejected atomically with a secret-free error diagnostic and no fallback suffix.

### Startup partial recovery vs. atomic live-reload rejection
- **Given:** A startup config with one valid `[shells.ok]`, one invalid `[shells.bad]`, one valid `[profiles.good]` referencing `ok`, one `[profiles.broken]` referencing `bad`, and `[shell]` referencing `missing` alongside a valid `directory`.
- **When:** Loaded via `load_from_path` at startup vs. `candidate_from_source` on live reload.
- **Then:** Startup keeps `shells.ok` and `profiles.good`, excludes `shells.bad` and `profiles.broken`, and recovers `[shell]` to platform default `program = None`, `args = []` while retaining valid `[shell].directory` and emitting error diagnostics. Live reload rejects the entire candidate and keeps the previously accepted settings intact.

### Server `ShellCommand` execution policy and backward compatibility
- **Given:** A config with both legacy standalone `[shell]`/`[profiles.legacy]` and shell-backed `[shell]`/`[profiles.modern]`.
- **When:** `harbor-server` calls `default_shell_command`, `resolve_profile_launch`, and `resolve_restored_pane_command`.
- **Then:** All commands carry the expected `program`, `args`, `environment`, and `directory`; `[shell]` commands keep `ExecutablePolicy::LegacyFallback`, `[profiles.*]` commands keep `ExecutablePolicy::Strict`, and `ConfigUpdateDto.profiles` includes both `legacy` and `modern` without exposing `[shells.*]` entries.

### Quick Save preserves `[shells.<id>]`
- **Given:** A config containing `[shells.pwsh]`, comments, and a shell-backed profile.
- **When:** `append_profile` saves a new `SessionProfile`.
- **Then:** `[shells.pwsh]`, existing profiles, and comments are preserved verbatim, and the new `[profiles.saved-N]` is written standalone and validates cleanly via `candidate_from_source`.

## Decisions

- **Choice:** `[shells.<id>]` is a reusable definition catalog only; do not list it directly in the Profile Chooser (`PaletteLevel::Profiles`).
  - **Reason/source:** User decision (1A) and [ADR 0134](../adr/0134-reusable-shell-definitions-and-launch-overrides.md); avoids `harbor-ipc` protocol churn and UI chooser redesign while letting `[profiles.<id>]` serve as the user-facing launch catalog.
- **Choice:** Restrict `[shells.<id>]` to `program` (required), `args`, and `environment`; forbid `directory`, shell-to-shell chaining, and unknown keys; make `shell`/`program` mutually exclusive; forbid `shell`/`extra_args` on `[profiles.<id>.project]`; keep Quick Save writing standalone profiles.
  - **Reason/source:** User decision (Q2) and [ADR 0134](../adr/0134-reusable-shell-definitions-and-launch-overrides.md).
- **Choice:** Use mutually exclusive `args` (replace, `[]` clears) and `extra_args` (append; requires `shell = "<id>"`).
  - **Reason/source:** User decision (Q3) and [ADR 0134](../adr/0134-reusable-shell-definitions-and-launch-overrides.md).
- **Choice:** Reject invalid reloads atomically; at startup exclude invalid shells/profiles and recover `[shell]` executable/args to platform defaults; retain `LegacyFallback` for `[shell]` and `Strict` for `[profiles.<id>]`.
  - **Reason/source:** User decision (Q4), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md), [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), and [ADR 0134](../adr/0134-reusable-shell-definitions-and-launch-overrides.md).

### Accepted low-risk assumptions
- `ShellId` follows the `ProfileId` grammar: nonempty ASCII `[A-Za-z0-9_-]+`.
- Environment merging replaces case-variant keys on Windows with launch-layer spelling and value; non-Windows matches exact keys; `""` overrides to empty string rather than deletion.
- Bilingual documentation (`docs/app/configuration.md`, `docs/zh-CN/app/configuration.md`) and `config.example.toml` are updated together per [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md).
- Cold-start workspace restoration (`restore.rs`) uses resolved `SessionProfile` / `ShellSettings` with no `workspace-state.json` schema change.
- Diagnostics never expose environment values or raw TOML source snippets.

## Test Plan

- **Unit tests (`crates/harbor-config`):** `[shells.<id>]` parsing and validation (valid/invalid IDs, required `program`, forbidden `directory`/`shell`/unknown keys, `args`, `environment`, redacted `Debug`), `[shell]` and `[profiles.<id>]` references (`shell` vs `program` exclusivity, `args` replace incl. `[]`, `extra_args` append, conflicts, standalone `extra_args`, `project` prohibition), cross-layer environment merging (Windows case-insensitive replacement, `""` override, protected `TERM`), startup partial recovery vs. atomic `candidate_from_source` rejection (with suffix stripping), backward compatibility, and `profile_save::append_profile` preservation.
- **Launch & restore tests (`crates/harbor-server`):** Verify resolved `ShellCommand` `program`/`args`/`environment`/`directory` and `ExecutablePolicy` (`LegacyFallback` vs `Strict`) for `default_shell_command`, `resolve_profile_launch`, and `resolve_restored_pane_command`.
- **Verification commands:** `pwsh -NoProfile -File scripts/dev/check_quick.ps1` and `cargo test --locked -p harbor-config -p harbor-server` (plus full workspace test run before finishing PR #349).

## Out of Scope

- Exposing `[shells.<id>]` directly as standalone entries in the Profile Chooser or bumping `harbor-ipc` `PROTOCOL_VERSION`.
- Shell-to-shell inheritance (`[shells.a]` referencing `shell = "b"`).
- Default `directory` on `[shells.<id>]`.
- Automatic migration or rewriting of existing user `config.toml` files.
- Quick Save automatically extracting `[shells.<id>]` definitions or emitting `shell = "<id>"` references.

## Future Evolution

- If users later want direct shell launching from the Profile Chooser without creating `[profiles.<id>]` entries, revisit with an optional `[shells.<id>].name` display label and a dedicated `harbor-ipc` protocol extension.
