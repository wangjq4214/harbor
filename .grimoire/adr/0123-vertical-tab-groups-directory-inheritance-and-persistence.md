# Vertical Tab Groups, Directory Inheritance, and Per-Group Persistence

**Status:** Active
**Date:** 2026-12-18
**Applies to:** `crates/harbor-server/src/group_state.rs`, `crates/harbor-server/src/workspace/groups.rs`, `crates/harbor-server/src/workspace/tabs.rs`, `crates/harbor-app-ui/src/tab_rail.rs`
**Enforced by:** `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-app-ui/src/workspace/tests/tab_groups.rs`
**Revisit when:** Tab groups become multi-window workspaces or persisted group definitions move into config.toml.
**Extends:** [ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0122](./0122-home-directory-launch-fallback-and-tilde-expansion.md).
**Extended by:** [ADR 0128](./0128-osc99-working-directory-and-active-pane-inheritance.md) (prioritizes active-pane validated local OSC 9;9/OSC 7 CWD over `group.default_directory` when opening a new tab inside the active pane's own group, and uses `group.default_directory` as split fallback); [ADR 0131](./0131-dev-and-named-instance-server-isolation.md) (isolates `tab-groups.json` persistence for debug-dev and explicit named instances so they do not pollute `~/.harbor/tab-groups.json`); [ADR 0135](./0135-controlled-local-reparse-point-validation-and-path-semantics.md) (controlled local reparse-point validation preserving logical path naming for hover-merge); [ADR 0136](./0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md) (preserves `group.default_directory > initial_directory` split precedence and aligns Git Bash `/c/...` translation across same-group new tabs and hover-merge).
**Note (2026-12-30):** Tab-group actions and tab/topology projection moved from `workspace/topology.rs` into `crates/harbor-server/src/workspace/groups.rs` and `crates/harbor-server/src/workspace/tabs.rs` with unchanged group persistence and directory inheritance.
**Note (2027-01-02):** Top-level group drag reordering landed via `GroupActionDto::MoveGroup` (IPC v35), clamping drops below ungrouped pinned tabs ([ADR 0155](./0155-tab-manual-rename-preset-color-tags-and-pinned-close-protection.md)) and syncing `tab-groups.json` when `persistent = true` group order changes.

## Context

Harbor's vertical `tab_rail` currently renders a flat list of tabs owned by a single `ServerWorkspace` in `harbor-server`. Users working across multiple repositories or task contexts want two related capabilities without turning Harbor into a heavyweight multi-workspace IDE:

1. Visually grouping tabs inside the existing vertical tab rail, with lightweight Edge-style drag-and-drop and hover-to-group ergonomics.
2. Ensuring new terminal tabs opened inside a group share a consistent optional default working directory, while giving future native Git UI a stable directory context to bind to.

Two architectural approaches were considered:
- **Multi-level Workspaces:** Separate workspace switcher hiding non-active workspaces' tabs and scoping shortcuts per workspace. Rejected for v1 because it fragments visibility across concurrent terminal/agent workflows, complicates `Compact` rail mode and `Ctrl+1..9` semantics, and adds unnecessary UI weight.
- **Vertical Tab Groups (chosen):** Server-owned `TabGroup` containers inside the single vertical `tab_rail`, coexisting with top-level ungrouped tabs and carrying an optional `default_directory` plus an independent per-group `persistent` toggle.

## Decision

- **Server-authoritative `TabGroup` topology:** `harbor-server` owns tab groups (`id`, `name`, optional `default_directory`, `collapsed`, `persistent`, ordered membership) alongside ungrouped top-level tabs and synchronizes them to `harbor.exe` over `harbor-ipc` ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)). Top-level ungrouped tabs remain supported with unchanged default behavior when no groups are created.
- **Directory inheritance precedence:**
  - Ordinary new tabs spawned in a group (via group `+` or `Ctrl+T` when a tab in that group is active) resolve their working directory in order: group `default_directory` → `[shell].directory` → user home `~` ([ADR 0122](./0122-home-directory-launch-fallback-and-tilde-expansion.md)) → `harbor-server` inherited process `current_dir()`.
  - Named Session Profile launches extend [ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md) and [ADR 0122](./0122-home-directory-launch-fallback-and-tilde-expansion.md) to: explicit launch directory → profile `directory` → active/target group `default_directory` → usable local OSC 7 directory → user home `~` → process `current_dir()`.
  - Group `default_directory` supports leading `~`, `~/...`, and `~\...` tilde expansion consistent with [ADR 0122](./0122-home-directory-launch-fallback-and-tilde-expansion.md).
- **Per-group persistence isolated from `config.toml`:** Each group independently controls `persistent: bool` (default `false`, runtime-only). Groups with `persistent = true` serialize only their group definitions (`id`, `name`, `default_directory`, `collapsed`, relative persisted order) atomically to a dedicated local state file (`~/.harbor/tab-groups.json`, or beside `harbor.exe` when `Portable Distribution Mode` is active per [ADR 0057](./0057-windows-installation-and-portable-isolation.md)). Writing group state never mutates `config.toml`, never triggers configuration reload, and never auto-relaunches terminal processes on `harbor-server` restart (persisted groups restore as empty groups ready for `+`). Turning `persistent` off removes the group from the state file without deleting the live runtime group.
- **Safe empty-group and deletion semantics:** Closing the last tab in a group retains the empty group until explicitly deleted. Deleting a non-empty group moves its member tabs to ungrouped rather than terminating running terminal sessions.
- **UI & popup boundaries:** Group headers, context menus, and edit popups follow `Application UI Composition` ([ADR 0116](./0116-prefer-view-macro-for-application-ui-composition.md)) and participate in `PopupSlot` single-slot exclusivity ([ADR 0077](./0077-extensible-exclusive-application-popups.md)).

## Consequences

- Keeps Harbor's side rail single-level and lightweight while establishing a per-group directory anchor that future native Git UI can bind to (falling back to the active session's usable local OSC 7 directory for ungrouped tabs).
- Avoids mixing mutable UI/session state with user-authored TOML settings in `config.toml`.
- If multi-project isolation is ever required later, a group-focus/filter view can be layered on top of `TabGroup` without breaking the underlying server topology or persistence schema.
