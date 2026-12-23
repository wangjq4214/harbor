# Split-Pane Source-Shell Inheritance and WSL/Git Bash Path Handling

**Spec ID:** 0079
**Status:** Implemented
**Date:** 2026-12-23
**Sources:** GitHub Issues [#302](https://github.com/wangjq4214/harbor/issues/302) and [#312](https://github.com/wangjq4214/harbor/issues/312), Draft PR [#303](https://github.com/wangjq4214/harbor/pull/303) commit `bd55a136fb07063554271c4751d18dbee5fbbbee`, [ADR 0136](../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md), [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0110](../adr/0110-last-recognized-agent-launch-with-original-arguments.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md), [ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md); affected surfaces: `crates/harbor-terminal/src/parser/osc9.rs`, `crates/harbor-pty/src/local_directory.rs`, `crates/harbor-pty/src/lib.rs`, `crates/harbor-server/src/workspace.rs`, `crates/harbor-server/src/workspace/session.rs`, `crates/harbor-server/src/workspace/shell_inherit.rs`, `crates/harbor-server/src/workspace/topology.rs`, `crates/harbor-server/src/workspace/tests.rs`, `docs/app/configuration.md`, `docs/terminal/vt.md`, `docs/terminal/security.md`, and `docs/zh-CN/` mirrors.

## Requirements

1. **Profile-aware split command resolution and `[shell]` hot-reload semantics:**
   - **Ordinary default-shell tabs (`profile_id == None`, not an `OSC 7577` resumed session):** Use the latest accepted `[shell]` configuration after hot reload ([ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md)).
   - **Named Session Profile tabs (`profile_id == Some(id)`, `profile.project.is_none()`):** Resolve from the current accepted profile in `settings.profiles`, preserving `ExecutablePolicy::Strict` ([ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md)) and propagating `profile_id` to the newly split pane ([ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md)). If the profile was removed in a later reload, fall back cleanly to default `[shell]`.
   - **One-shot Project Recipe tabs (`profile.project.is_some()`, [ADR 0110](../adr/0110-last-recognized-agent-launch-with-original-arguments.md)) and `OSC 7577` resumed sessions ([ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md)):** Never clone one-shot `-Command` / `-lc` agent or resume arguments. Spawn a clean interactive shell for that environment:
     - `ProjectEnvironment::LocalPwsh` → `pwsh.exe -NoLogo` (`ExecutablePolicy::Strict`).
     - `ProjectEnvironment::Wsl { distribution }` → `wsl.exe --distribution <distribution>` (`ExecutablePolicy::Strict`).
     - `ProjectEnvironment::Ssh` and `OSC 7577` resumed sessions → default `[shell]`.
   - Always recompute `ShellCommand.inject_osc7577_token` via `should_inject_osc7577_token` for the resulting program.

2. **Split directory precedence:**
   - Resolve working directory in strict order:
     1. Source/active pane validated CWD (`OSC 9;9` / `OSC 7`, including WSL `--cd` and Git Bash `/c/...` translation);
     2. Owning `group.default_directory` (if the tab belongs to a group; fail visibly if invalid per [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md) and [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md));
     3. Source `launch_provenance().initial_directory` (only when ungrouped or owning group has no `default_directory`, and still a valid local directory);
     4. `[shell].directory`;
     5. User home `~`;
     6. Process `current_dir()`.

3. **WSL working-directory inheritance:**
   - **Allowlisted `OSC 9;9` WSL UNC paths:** In `crates/harbor-terminal/src/parser/osc9.rs`, accept `\\wsl.localhost\<distro>[...]` and `\\wsl$\<distro>[...]` (case-insensitive prefix; rejecting empty/`.`/`..`/forbidden-char distro names and `.`/`..` traversal segments), normalized to `WorkingDirectoryMetadata { host: Some("wsl.localhost"), path: "/<distro>[/...]" }`. Invalid WSL UNC payloads are consume-ignored and never fall back to `OSC 9` notifications. `harbor_pty::local_directory` / `native_local_path` continue to reject `wsl.localhost` so WSL UNC is never treated as a Win32 local directory.
   - **`OSC 7` local hostnames for WSL:** In `apply_wsl_working_directory`, accept POSIX Linux absolute paths when `meta.host()` is `None`, `localhost`, or an OS-reported local computer name (reusing `harbor_pty::local_directory::is_local_host`). Continue rejecting remote authorities, Windows drive paths, and `..` traversal.
   - **Complete `wsl.exe` option parsing:** Handle value-taking options (such as `-d`/`--distribution`, `-u`/`--user`, `--cd`, `--shell-type`), boolean flags, `--flag=value`, and stop at `--`, `-e`, `--exec`, or the first positional command token (e.g., `wsl.exe -d Ubuntu bash`) so `-d` / `--cd` are always inserted before command arguments and never after them.

4. **Git Bash / MSYS `/c/...` path translation symmetry:**
   - Apply `translate_msys_drive_path` consistently across:
     - `resolve_split_command` (split pane),
     - `shell_command_for_group` (same-group new tab), and
     - `GroupActionDto::CreateFromTabs` (hover-merge)
     whenever the source session runs a POSIX Windows shell (`bash`/`sh`/`zsh`, optional `.exe`).

5. **Quiet CWD output draining:**
   - In `drain_session_output` (`crates/harbor-server/src/workspace/session.rs`), `WorkingDirectoryChanged` and `WorkingDirectoryReset` do not set `topology_changed = true` (since `WorkspaceTopologyDto` does not contain `working_directory`), while strictly preserving `local_cwd_changed` tracking and `mark_workspace_state_dirty(now)` for `workspace-state.json` ([ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md)).

6. **Scoped bilingual documentation:**
   - Update `docs/app/configuration.md`, `docs/terminal/vt.md`, `docs/terminal/security.md`, and their `docs/zh-CN/` mirrors strictly for `#312` behavior, without introducing `#310` or `#311` claims ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)).

7. **Delivery isolation:**
   - Ship on its own dedicated branch and PR scoped strictly to [#312](https://github.com/wangjq4214/harbor/issues/312), independent of [#310](https://github.com/wangjq4214/harbor/issues/310) and [#311](https://github.com/wangjq4214/harbor/issues/311).

## Solution

Add an allowlisted WSL UNC parser in `harbor-terminal` and expose `is_local_host` from `harbor-pty`. Implement `crates/harbor-server/src/workspace/shell_inherit.rs` and wire it cleanly into `resolve_split_command`, `shell_command_for_group`, `CreateFromTabs`, and `execute_pane_action_inner` (to propagate `profile_id` on split). Keep `drain_session_output` quiet on CWD-only changes while preserving `local_cwd_changed`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| WSL UNC parser (`harbor-terminal`) | `crates/harbor-terminal/src/parser/osc9.rs` → `harbor-server` | Raw `OSC 9;9` payload (`<= 2048` bytes) | Normalized `WorkingDirectoryMetadata { host: Some("wsl.localhost"), path: "/<distro>[/...]" }`; malformed inputs consume-ignored without notification fallback |
| Local host predicate (`harbor-pty`) | `crates/harbor-pty/src/local_directory.rs` → `harbor-server` (`shell_inherit.rs`) | Authority hostname `&str` | `is_local_host(host)` matching `localhost` or OS-reported local computer name without DNS lookup |
| Split & POSIX path helpers (`harbor-server`) | `shell_inherit.rs` → `session.rs`, `workspace.rs`, `topology.rs` | Session provenance, `profile_id`, `WorkingDirectoryMetadata`, `settings` | Profile-aware `ShellCommand` (`ExecutablePolicy::Strict` for Named Profiles, clean shells for Project Recipes / `OSC 7577` resumes, recomputed `inject_osc7577_token`), WSL `--cd` insertion before command args, MSYS `/c/...` translation |

## End-to-End Tests

### Splitting a Project Recipe or `OSC 7577` resumed tab does not relaunch one-shot args
- **Given:** Active tabs launched from (a) a `LocalPwsh` project recipe with agent args, (b) a `Wsl` project recipe for `Ubuntu`, (c) an `Ssh` project recipe, and (d) an `OSC 7577` resumed session.
- **When:** The user triggers `SplitHorizontal` or `SplitVertical` on each tab.
- **Then:** None of the split panes clone `-Command` / `-lc` agent or resume args: (a) opens clean `pwsh.exe -NoLogo` (`Strict`), (b) opens clean `wsl.exe --distribution Ubuntu` (`Strict`), and (c)/(d) open the default `[shell]`.

### Moved tab into a group respects `group.default_directory` over `initial_directory`
- **Given:** A tab launched from `dir_a` with no reported `OSC 7` / `OSC 9;9` CWD is moved into a tab group with `default_directory = dir_b` (and separately into a group with a missing/invalid `default_directory`).
- **When:** The user splits the tab.
- **Then:** When `dir_b` is valid, the split launches in `dir_b` (not `dir_a`); when `group.default_directory` is invalid/missing, splitting fails visibly instead of falling back to `dir_a`.

### Named Profile split preserves `Strict` policy and `profile_id`
- **Given:** A tab launched from a Named Profile `work` (`profile.project.is_none()`).
- **When:** The user splits the pane (and also tests after `work` is removed in a config reload).
- **Then:** While `work` exists, the split uses the current accepted `work` profile with `ExecutablePolicy::Strict` and stores `profile_id = Some("work")`; after `work` is removed, the split falls back cleanly to default `[shell]`.

### WSL `OSC 7` local hostnames and direct `wsl.exe` command parsing
- **Given:** A WSL session invoked as `wsl.exe -d Ubuntu bash` (without `--exec`) reports `file://localhost/home/alice` or `file://<local-hostname>/home/alice` (or `OSC 9;9;\\wsl.localhost\Ubuntu\home\alice`).
- **When:** The user splits the pane.
- **Then:** `apply_wsl_working_directory` inserts `--cd /home/alice` (and `-d Ubuntu` when absent) before `bash`, yielding `["-d", "Ubuntu", "--cd", "/home/alice", "bash"]`; remote hostnames, distro mismatches, and `..` traversal are rejected.

### Git Bash `/c/...` translation symmetry
- **Given:** A Git Bash session reporting `OSC 9;9;/c/Users/Alice/repo`.
- **When:** The user (a) splits the pane, (b) opens a new tab in the same active group, and (c) hover-merges the tab with another ungrouped tab (`CreateFromTabs`).
- **Then:** All three operations consistently translate `/c/Users/Alice/repo` to the local Windows directory `/C:/Users/Alice/repo`.

### Quiet CWD draining preserves `workspace-state.json` dirty tracking
- **Given:** A live session emits `OSC 9;9;<new_dir>` followed by `OSC 9;9;`.
- **When:** `drain_session_output` runs.
- **Then:** `outcome.topology_changed` is `false` for both events, while `local_cwd_changed` still marks workspace state dirty when `[workspace].restore_session = true`.

## Decisions

- **Choice:** Ordinary `[shell]` tabs follow latest accepted `[shell]` on split after hot reload; Named Profiles resolve from current accepted profile with `ExecutablePolicy::Strict` and propagate `profile_id`; Project Recipes and `OSC 7577` resumed tabs spawn clean environment shells without cloning one-shot args.
- **Reason/source:** Settled in `grimoire-refine` (2026-12-23); [ADR 0136](../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md), [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0110](../adr/0110-last-recognized-agent-launch-with-original-arguments.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md), [ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md).
- **Choice:** Keep `group.default_directory` ahead of `source initial_directory` (with `initial_directory` used only when ungrouped or owning group has no `default_directory`).
- **Reason/source:** Fixes the precedence and fail-visible error shadowing regression in `bd55a136`; [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0136](../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md).
- **Choice:** Include allowlisted WSL UNC parsing in `osc9.rs` and quiet CWD draining (preserving `local_cwd_changed`) in `#312`.
- **Reason/source:** Settled in `grimoire-refine` (2026-12-23); [ADR 0136](../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md).

## Test Plan

- `harbor-terminal` (`osc9.rs`): allowlisted `\\wsl.localhost\...` and `\\wsl$\...` parsing (case-insensitive, quoted, trailing slash) and rejection of `\\127.0.0.1\c$`, empty/`.`/`..`/bad-char distros, and traversal without notification fallback.
- `harbor-pty` (`local_directory.rs`): `local_directory` / `native_local_path` reject `wsl.localhost`; `is_local_host` matches `localhost` and local computer name, rejects remote names.
- `harbor-server` (`shell_inherit.rs`, `workspace/tests.rs`): unit and workspace tests for all 5 end-to-end scenarios above, plus `wsl_options_end` edge cases (`-d Ubuntu bash`, `-u root --cd /old zsh`, `--distribution=Ubuntu`, `--exec`, `--`, `-e`).
- Repository gates: `pwsh -NoProfile -File scripts/dev/check_quick.ps1` and `cargo test --workspace`.

## Out of Scope

- `TERM_PROGRAM` / `TERM_PROGRAM_VERSION` child environment injection (tracked under [#310](https://github.com/wangjq4214/harbor/issues/310)).
- Controlled local reparse-point validation and `inspect_local_directory` TOCTOU fix (tracked under [#311](https://github.com/wangjq4214/harbor/issues/311) / [Spec 0078](./0078-controlled-local-reparse-point-validation.md)).
