# Split-Pane Source-Shell Inheritance and WSL/Git Bash Path Handling

**Status:** Active
**Date:** 2026-12-23
**Applies to:** `crates/harbor-server/src/workspace/shell_inherit.rs`, `crates/harbor-terminal/src/parser/osc9.rs`, `crates/harbor-server/src/workspace/session.rs`
**Enforced by:** `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-terminal/src/parser/osc_action_tests.rs`
**Revisit when:** Split-pane shell inheritance, Project Recipe/OSC 7577 non-cloning, or WSL/Git Bash path translation rules change.
**Extends:** [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md), [ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0110](./0110-last-recognized-agent-launch-with-original-arguments.md), [ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md), [ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](./0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0132](./0132-opt-in-workspace-layout-and-session-restoration.md), [ADR 0133](./0133-osc7577-program-resume-protocol-and-trust-policy.md).

## Context

GitHub Issue [#312](https://github.com/wangjq4214/harbor/issues/312) (parent epic [#302](https://github.com/wangjq4214/harbor/issues/302), split out from Draft PR [#303](https://github.com/wangjq4214/harbor/pull/303) commit `bd55a136fb07063554271c4751d18dbee5fbbbee`) addresses source-shell inheritance on split, WSL working-directory handling, and Git Bash `/c/...` path translation.

Review of `bd55a136` against current `main` (which now includes workspace layout persistence from `#345` / [ADR 0132](./0132-opt-in-workspace-layout-and-session-restoration.md) and `OSC 7577` program resume from `#346` / [ADR 0133](./0133-osc7577-program-resume-protocol-and-trust-policy.md)) identified the following defects and contract gaps:

1. **One-shot argument cloning:** `base_split_command` blindly cloned `launch_provenance().args`, which breaks Project Recipe sessions ([ADR 0110](./0110-last-recognized-agent-launch-with-original-arguments.md): local `pwsh -Command "Set-Location ...; & $p @a"`, WSL `--exec bash -lc "cd -- ..."`, SSH) and `OSC 7577` resumed sessions (`crates/harbor-server/src/resume_executor.rs`: `pwsh -NoLogo -NoExit -Command ... & $p @a`) by jumping back to the old directory or relaunching an agent/program on split.
2. **Directory precedence regression:** Putting `launch_provenance().initial_directory` ahead of `group.default_directory` prevents tabs moved into a group from inheriting the group's default directory and shadows fail-visible errors for invalid `group.default_directory` values ([ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](./0128-osc99-working-directory-and-active-pane-inheritance.md)).
3. **Strict policy downgrade and missing reload semantics:** Hardcoding `ExecutablePolicy::LegacyFallback` downgraded Named Profiles ([ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md)), did not propagate `ServerSession.profile_id`, did not recompute `ShellCommand.inject_osc7577_token`, and left `[shell]` hot-reload behavior for splitting pre-existing tabs undefined.
4. **WSL `OSC 7` host rejection and incomplete `wsl_options_end`:** `apply_wsl_working_directory` rejected standard `file://localhost/home/...` and `file://<hostname>/home/...` URIs, and `wsl_options_end` only recognized `--`, `-e`, and `--exec`, failing on direct commands like `wsl.exe -d Ubuntu bash`.
5. **Asymmetric Git Bash `/c/...` translation:** `translate_msys_drive_path` was only applied in `resolve_split_command`, omitting `shell_command_for_group` and `GroupActionDto::CreateFromTabs`.
6. **Unnecessary topology-changed signal on CWD updates:** `WorkingDirectoryChanged` / `WorkingDirectoryReset` do not mutate `WorkspaceTopologyDto`, yet previously set `topology_changed = true`.

## Decision

1. **Profile-aware source-shell split inheritance and `[shell]` hot-reload semantics:**
   - **Ordinary default-shell tabs (`profile_id == None`, not an `OSC 7577` resumed session):** Follow the **latest accepted `[shell]`** configuration after hot reload, preserving [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md).
   - **Named Session Profile tabs (`profile_id == Some(id)`, `profile.project.is_none()`):** Resolve from the current accepted profile in `settings.profiles`, preserving `ExecutablePolicy::Strict` ([ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md)) and propagating `profile_id` to the newly split pane for layout restoration fidelity ([ADR 0132](./0132-opt-in-workspace-layout-and-session-restoration.md)). If the profile was removed in a later reload, fall back cleanly to default `[shell]`.
   - **One-shot Project Recipe tabs (`profile.project.is_some()`, [ADR 0110](./0110-last-recognized-agent-launch-with-original-arguments.md)) and `OSC 7577` resumed sessions ([ADR 0133](./0133-osc7577-program-resume-protocol-and-trust-policy.md)):** Never clone one-shot `-Command` / `-lc` agent or resume arguments. Spawn a clean interactive shell for that environment:
     - `ProjectEnvironment::LocalPwsh` → `pwsh.exe -NoLogo` (`ExecutablePolicy::Strict`).
     - `ProjectEnvironment::Wsl { distribution }` → `wsl.exe --distribution <distribution>` (`ExecutablePolicy::Strict`).
     - `ProjectEnvironment::Ssh` and `OSC 7577` resumed sessions → default `[shell]` (avoiding unintended remote reconnects or agent/TUI relaunches).
   - Always recompute `inject_osc7577_token` via `should_inject_osc7577_token` for the resulting program.

2. **Split directory precedence:**
   - Resolve in order:
     `source/active pane validated CWD (OSC 9;9 / OSC 7, including WSL --cd and Git Bash /c/...)` → `owning group.default_directory (if in a group; fail visibly if invalid per ADR 0123 / ADR 0128)` → `source launch_provenance().initial_directory (only when ungrouped or owning group has no default_directory, and still a valid local directory)` → `[shell].directory` → `user home ~` → `process current_dir()`.

3. **WSL `OSC 9;9` UNC allowlist, `OSC 7` local hostnames, and complete `wsl.exe` option parsing:**
   - Allowlist `\\wsl.localhost\<distro>[...]` and `\\wsl$\<distro>[...]` in `crates/harbor-terminal/src/parser/osc9.rs`, normalized to `WorkingDirectoryMetadata { host: Some("wsl.localhost"), path: "/<distro>[/...]" }` strictly for `wsl.exe --cd` split inheritance. `harbor_pty::local_directory` continues to reject `wsl.localhost` so WSL UNC paths are never treated as Win32 local directories.
   - In `apply_wsl_working_directory`, accept POSIX Linux absolute paths when `meta.host()` is `None`, `localhost`, or an OS-reported local computer name (reusing `harbor_pty::local_directory::is_local_host`), while continuing to reject remote authorities, Windows drive paths, and `..` traversal.
   - Parse `wsl.exe` options completely (handling value-taking options such as `-d`/`--distribution`, `-u`/`--user`, `--cd`, `--shell-type`, boolean flags, and `--flag=value`, stopping at `--`, `-e`, `--exec`, or the first positional command token such as `wsl.exe -d Ubuntu bash`) so `-d` / `--cd` are always inserted before command arguments.

4. **Git Bash / MSYS `/c/...` path translation symmetry:**
   - Apply `translate_msys_drive_path` consistently across `resolve_split_command`, `shell_command_for_group` (same-group new tab), and `GroupActionDto::CreateFromTabs` (hover-merge) whenever the source session runs a POSIX Windows shell (`bash`/`sh`/`zsh`, optional `.exe`).

5. **Quiet CWD output draining:**
   - Because `WorkingDirectoryChanged` / `WorkingDirectoryReset` do not mutate `WorkspaceTopologyDto`, `drain_session_output` does not set `topology_changed = true` for CWD-only updates, while strictly preserving `local_cwd_changed` tracking for debounced `workspace-state.json` persistence ([ADR 0132](./0132-opt-in-workspace-layout-and-session-restoration.md)).

## Alternatives Rejected

- **Cloning `launch_provenance().args` unconditionally for all splits:** Rejected because it re-runs one-shot Project Recipe and `OSC 7577` resume commands and jumps back to the initial directory.
- **Putting `source initial_directory` ahead of `group.default_directory`:** Rejected because it breaks group directory inheritance for moved tabs and suppresses fail-visible errors for invalid `group.default_directory` values.
- **Splitting `Ssh` project recipes by cloning `ssh -t -- <dest>`:** Rejected to avoid unintended remote reconnections on split; falls back to default `[shell]`.
- **Treating `\\wsl.localhost\...` as a Win32 local directory in `harbor_pty::local_directory`:** Rejected to preserve the local-volume security boundary; WSL UNC metadata is used strictly for `wsl.exe --cd`.

## Consequences

- Split panes honor Named Profile strictness and `profile_id` propagation, follow latest accepted `[shell]` for ordinary tabs, and never relaunch one-shot Project Recipe or `OSC 7577` resume commands.
- `group.default_directory` fail-visible behavior under [ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md) and [ADR 0128](./0128-osc99-working-directory-and-active-pane-inheritance.md) is preserved.
- WSL (`OSC 9;9` UNC allowlist, `OSC 7` local hostnames, direct `wsl.exe` commands) and Git Bash (`/c/...` symmetry across split, same-group new tab, and hover-merge) behave consistently.
- CWD-only updates avoid redundant topology broadcasts while keeping `workspace-state.json` dirty-tracking intact.
- Delivered on its own dedicated branch and PR scoped to [#312](https://github.com/wangjq4214/harbor/issues/312), separate from [#310](https://github.com/wangjq4214/harbor/issues/310) and [#311](https://github.com/wangjq4214/harbor/issues/311).
