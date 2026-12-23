# Split Source-Shell Inheritance, Precedence, WSL, and Git Bash Symmetry

**Ticket ID:** T0002
**Source:** [Spec 0079](../../spec/0079-split-pane-source-shell-wsl-git-bash-inheritance.md), [ADR 0136](../../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md), GitHub Issues [#302](https://github.com/wangjq4214/harbor/issues/302) and [#312](https://github.com/wangjq4214/harbor/issues/312)
**Status:** Done

## Goal

Implement `shell_inherit.rs` and integrate all `#312` server contracts into `harbor-server`: profile-aware split command resolution (preserving `ExecutablePolicy::Strict` and `profile_id`, avoiding one-shot Project Recipe and `OSC 7577` resume arg cloning, keeping `[shell]` hot-reload semantics), fixed directory precedence (`group.default_directory > initial_directory`), WSL `OSC 7` local-host and complete `wsl_options_end` handling, Git Bash `/c/...` symmetry across split / same-group new tab / `CreateFromTabs`, and quiet CWD draining preserving `local_cwd_changed`.

## Affected Surfaces

- `crates/harbor-server/src/workspace/shell_inherit.rs` — new helper module for split command resolution, `is_wsl_program`, `is_posix_windows_shell`, `translate_msys_drive_path`, complete `wsl_options_end`, `strip_wsl_cd_args`, `apply_wsl_working_directory`, and unit tests.
- `crates/harbor-server/src/workspace.rs` — register `mod shell_inherit;` and apply Git Bash `/c/...` translation in `shell_command_for_group`.
- `crates/harbor-server/src/workspace/session.rs` — update `resolve_split_command` to return profile-aware `(ShellCommand, Option<LocalDirectory>, Option<ProfileId>)` (with recomputed `inject_osc7577_token` and fixed directory precedence) and remove `topology_changed = true` from CWD-only events in `drain_session_output` while preserving `local_cwd_changed`.
- `crates/harbor-server/src/workspace/topology.rs` — propagate `profile_id` via `split_active_pane_with_profile` on split and apply Git Bash `/c/...` translation in `GroupActionDto::CreateFromTabs`.
- `crates/harbor-server/src/workspace/tests.rs` — add/update focused workspace tests covering every scenario in [Spec 0079](../../spec/0079-split-pane-source-shell-wsl-git-bash-inheritance.md).

## Approach

- Classify split source sessions cleanly:
  - Ordinary `[shell]` tabs (`profile_id == None`, not an `OSC 7577` resume session): follow latest accepted `[shell]`.
  - Named Session Profiles (`profile_id == Some(id)`, `profile.project.is_none()`): resolve from current accepted `settings.profiles` with `ExecutablePolicy::Strict` and propagate `profile_id`; fall back to default `[shell]` if removed.
  - Project Recipes (`profile.project.is_some()`): spawn clean `pwsh.exe -NoLogo` (`Strict`) for `LocalPwsh`, clean `wsl.exe --distribution <distro>` (`Strict`) for `Wsl`, or default `[shell]` for `Ssh`.
  - `OSC 7577` resumed sessions: detect resumed sessions (e.g., via session launch origin or matching marker without cloning `-Command ... & $p @a`) and fall back to default `[shell]`.
  - Always recompute `inject_osc7577_token` using `should_inject_osc7577_token`.
- Resolve split directories in strict order: `active pane validated CWD (incl. WSL --cd / Git Bash /c/...)` → `owning group.default_directory (fail visibly if invalid)` → `source launch_provenance().initial_directory (only when ungrouped or owning group has no default_directory and still valid)` → `[shell].directory` → `~` → `process current_dir()`.
- In `apply_wsl_working_directory`, accept POSIX Linux absolute paths when `meta.host()` is `None` or `harbor_pty::local_directory::is_local_host(host)`.
- In `wsl_options_end`, parse value-taking options (`-d`/`--distribution`, `-u`/`--user`, `--cd`, `--shell-type`), boolean flags, and `--flag=value`, stopping at `--`, `-e`, `--exec`, or the first positional command token (`wsl.exe -d Ubuntu bash`).
- Share one validated local-directory resolution helper across `resolve_split_command`, `shell_command_for_group`, and `CreateFromTabs` so POSIX Windows shells (`bash`/`sh`/`zsh`, optional `.exe`) consistently translate `/c/...` paths.

## Dependencies and Coordination

- **Blocked by:** `T0001` (needs `osc9.rs` WSL UNC metadata and `harbor_pty::local_directory::is_local_host`).
- **Blocks:** `T0003` (docs and final verification follow implementation).
- **Coordination risks:** Do not touch `crates/harbor-pty/src/local_directory.rs` reparse-point logic (`#311`) or `crates/harbor-pty/src/windows.rs` environment injection (`#310`). Keep `local_cwd_changed` and `mark_workspace_state_dirty(now)` intact in `drain_session_output` (`#345`).

## Acceptance

- [x] Ordinary `[shell]` tab splits follow the latest accepted `[shell]` after hot reload.
- [x] Named Profile splits resolve the current accepted profile with `ExecutablePolicy::Strict` and propagate `profile_id`; removed profiles fall back cleanly to default `[shell]`.
- [x] Project Recipe (`LocalPwsh`, `Wsl`, `Ssh`) and `OSC 7577` resumed tab splits never clone one-shot `-Command` / `-lc` agent or resume args.
- [x] `inject_osc7577_token` is recomputed via `should_inject_osc7577_token` for every split command.
- [x] Moving a tab into a group respects `group.default_directory` ahead of `source initial_directory`, and invalid `group.default_directory` surfaces a visible error.
- [x] `apply_wsl_working_directory` accepts Linux paths with `host = None`, `localhost`, and OS-reported local computer names, rejects remote hosts, distro mismatches, and `..` traversal, and inserts `-d`/`--cd` before direct commands like `wsl.exe -d Ubuntu bash`.
- [x] Git Bash `/c/...` path translation behaves consistently across `resolve_split_command`, `shell_command_for_group`, and `CreateFromTabs`.
- [x] `drain_session_output` does not set `topology_changed = true` on CWD-only `WorkingDirectoryChanged` / `WorkingDirectoryReset` events while preserving `local_cwd_changed` and `mark_workspace_state_dirty(now)`.
- [x] Focused unit and workspace tests in `shell_inherit.rs` and `workspace/tests.rs` pass.

## Out of Scope

- Local reparse-point validation and `inspect_local_directory` TOCTOU fixes (`#311`).
- `TERM_PROGRAM` / `TERM_PROGRAM_VERSION` injection (`#310`).
