# Prioritize Active-Pane CWD Inheritance in Server Workspace

**Ticket ID:** T0002
**Source:** [Spec 0070](../../spec/0070-osc99-cwd-and-active-pane-inheritance.md), GitHub Issue [#291](https://github.com/wangjq4214/harbor/issues/291), [ADR 0128](../../adr/0128-osc99-working-directory-and-active-pane-inheritance.md)
**Status:** Done

## Goal

Update `harbor-server` workspace launch resolution so validated local active-pane CWD (`OSC 9;9` / `OSC 7`) takes precedence over `group.default_directory` and `[shell].directory` on pane splits and same-group new tabs, while preserving handle pinning across `spawn_session`, non-active/empty group `+` behavior, ungrouped `Ctrl+T` behavior, Named Session Profile precedence, and visible failure for invalid explicit `group.default_directory`.

## Affected Surfaces

- `crates/harbor-server/src/workspace.rs` — update `shell_command_for_group` (or add a companion resolver) to return `Result<(ShellCommand, Option<LocalDirectory>)>` accepting optional `source_session` when opening in the active tab's own group.
- `crates/harbor-server/src/workspace/session.rs` — update `resolve_split_command` to return `Result<(ShellCommand, Option<LocalDirectory>)>` prioritizing source/active pane validated local CWD → owning group `default_directory` → `[shell].directory` → `~` → `process current_dir()`. Ensure `resolve_profile_launch` keeps existing precedence while automatically inheriting `OSC 9;9`.
- `crates/harbor-server/src/workspace/topology.rs` — keep `pinned: Option<LocalDirectory>` alive across `spawn_session` for both `create_tab_in_group` and `split_active_pane`; pass the active session when `TabActionDto::New` or `TabActionDto::NewInGroup(gid)` targets the active tab's group, and pass `None` when targeting a different or empty group.
- `crates/harbor-server/src/workspace/tests.rs` — update existing test assertions encoding superseded `[shell].directory > OSC 7` precedence and add comprehensive tests covering all precedence tiers, `OSC 9;9`, non-active/empty group isolation, Named Session Profiles, hover-merge, untrusted fallback, and broken `group.default_directory` error.

## Approach

- Keep `Option<LocalDirectory>` pinned for the entire `spawn_session` call on both splits and new tabs so ancestor handles cannot be swapped between validation and process creation.
- Reuse `harbor_pty::local_directory(meta.host(), meta.path())` without duplicating path validation in `harbor-server`.
- Determine same-group membership cleanly: when `group_id` is `Some(gid)` and the currently active tab has `tab.group_id == Some(gid)`, consult `tab.focused_session_id()`'s `working_directory` first; otherwise do **not** consult another group's active pane.
- When `resolve_split_command` finds no valid local CWD and the source session's tab belongs to a group with `default_directory = Some(raw)`, call `self.resolve_group_directory(raw)?` so invalid/missing `group.default_directory` fails visibly per ADR 0123.
- Leave ungrouped `NewTab` (`active_group == None`), `resolve_profile_launch`, and `CreateFromTabs` precedence unchanged.

## Dependencies and Coordination

- **Blocked by:** T0001 (requires `OSC 9;9` parsing into `WorkingDirectoryMetadata` and verified `local_directory` compatibility).
- **Blocks:** T0003 (`docs/app/configuration.md` and final repo quality gates depend on delivered server precedence and tests).
- **Coordination risks:** No `harbor-ipc` protocol changes needed; existing assertions in `crates/harbor-server/src/workspace/tests.rs` around line 215 (`[shell].directory > OSC 7`) must be updated cleanly.

## Acceptance

- [x] Splitting a pane prioritizes source/active pane validated local `OSC 9;9` / `OSC 7` CWD even when `[shell].directory` and owning `group.default_directory` are both configured.
- [x] Splitting a pane with no/untrusted CWD falls back to owning `group.default_directory` → `[shell].directory` → `~`, and fails visibly if the owning group's `default_directory` is invalid/missing.
- [x] Creating a new tab in the active tab's group (`TabActionDto::New` or `TabActionDto::NewInGroup(gid)` when active tab is in `gid`) prioritizes active-pane validated local `OSC 9;9` / `OSC 7` CWD over `group.default_directory` and `[shell].directory`.
- [x] Creating a new tab in a non-active or empty group ignores the active pane's CWD and uses the target group's `default_directory` → `[shell].directory` → `~`.
- [x] Ungrouped `NewTab` (`Ctrl+T`) retains `[shell].directory` → `~`.
- [x] Named Session Profiles and hover-merge (`CreateFromTabs`) retain existing precedence while automatically accepting `OSC 9;9`.
- [x] `LocalDirectory` ancestor handles remain pinned across `spawn_session` for both split and in-group new-tab launches.
- [x] `cargo test -p harbor-server` passes.

## Out of Scope

- Parser implementation changes (handled by T0001).
- `harbor-ipc` protocol version bump or frontend UI changes.
- Documentation updates (handled by T0003).
