# Vertical Tab Groups with Directory Context and Per-Group Persistence

**Spec ID:** 0062
**Status:** Implemented
**Date:** 2026-12-18
**Sources:** Conversation refinement (2026-12-18), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0122](../adr/0122-home-directory-launch-fallback-and-tilde-expansion.md), [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md), [ADR 0077](../adr/0077-extensible-exclusive-application-popups.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md).

## Requirements

- **R1 — Lightweight vertical Tab Groups alongside ungrouped tabs:** `harbor-server` owns an ordered set of `TabGroup` containers (`id`, `name`, optional `default_directory`, `collapsed`, `persistent`, ordered position) alongside top-level ungrouped tabs in the single vertical `tab_rail`. Ungrouped tabs remain supported at the top level with unchanged behavior when no groups exist.
- **R2 — Group lifecycle, empty retention, and safe deletion:** Users can create, rename, edit the default directory of, collapse/expand, and delete tab groups. Closing the last tab inside a group retains the empty group until explicitly deleted. Deleting a non-empty group moves its member tabs back to ungrouped without closing or killing their running terminal sessions.
- **R3 — Directory inheritance precedence and tilde expansion:**
  - Group `default_directory` supports leading `~`, `~/...`, and `~\...` tilde expansion consistent with [ADR 0122](../adr/0122-home-directory-launch-fallback-and-tilde-expansion.md).
  - Opening an ordinary new tab inside a group (clicking the group header's `+` action, or pressing `Ctrl+T` / `TabCommand::New` while a tab in that group is active) resolves the working directory in order: `group default_directory` → `[shell].directory` → user home `~` → `harbor-server` inherited process `current_dir()`.
  - Launching a Named Session Profile ([ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md)) resolves its directory in order: explicit launch directory → profile `directory` → active/target group `default_directory` → usable local OSC 7 directory → user home `~` → `harbor-server` inherited process `current_dir()`.
  - If a configured group `default_directory` fails validation or does not exist at spawn time, launch surfaces a visible error rather than silently changing directories.
- **R4 — Independent per-group persistence:**
  - Each group independently controls `persistent: bool` (default `false`, runtime-only in `harbor-server`).
  - Groups with `persistent = true` atomically persist only their group definitions (`id`, `name`, `default_directory`, `collapsed`, relative persisted order) to a dedicated local state file (`~/.harbor/tab-groups.json`, or beside `harbor.exe` in Portable Distribution Mode per [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)).
  - Persisting tab groups never writes to `config.toml`, never triggers configuration reload, and never auto-relaunches terminal shells on `harbor-server` restart (persisted groups restore on startup as empty groups ready for `+`).
  - Turning `persistent` off removes that group from the state file immediately without deleting the live runtime group or its tabs.
- **R5 — Group right-click context menu and exclusive popups:** Right-clicking a group header opens an in-window context menu controlling that group's actions: New tab in group, Rename / Edit default directory, Toggle persistence (`persistent`), Collapse / Expand, and Delete / Ungroup. Both the context menu and the group create/edit overlay participate in `PopupSlot` single-slot exclusivity ([ADR 0077](../adr/0077-extensible-exclusive-application-popups.md)) and use `harbor_widget::view!` composition ([ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)).
- **R6 — Edge-style drag-and-drop and hover-to-group:**
  - Dragging a tab reorders tabs within the ungrouped area or within a group, drags a tab onto a group header or into a group's slot to add it to that group, and drags a grouped tab to the ungrouped area to ungroup it.
  - Dragging an ungrouped tab and hovering over another ungrouped tab for a short dwell threshold (assumption: ~350ms, showing a clear merge highlight) and releasing creates a new temporary (`persistent = false`) group containing both tabs.
  - *Explicit assumption (editable by user via group edit):* Hover-merged groups infer `default_directory` from the target tab's usable local OSC 7 directory (if available; otherwise `None`) and default the group name to that directory's basename or `Group N`.
- **R7 — `Compact` rail mode and server-authoritative reattach sync:** In `Compact` rail presentation, grouped tabs remain distinguishable and usable without overflowing the compact rail width, and `Ctrl+1..9` / next/previous tab navigation continue to work predictably over the visible rail order. Closing and reattaching `harbor.exe` to `harbor-server` preserves exact group topology, collapse state, persistence flags, and member assignments ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).

## Solution

Represent tab groups as server-authoritative state inside `ServerWorkspace` (`crates/harbor-server`), extend `WorkspaceTopologyDto` and `ClientMessage` / `TabActionDto` in `harbor-ipc` so every attached `harbor.exe` client projects identical group structure via `TabManager` / `TabUiState`, and render interactive group headers, right-click context menus, edit popups, and Edge-style drag/hover-to-group targets in `harbor-app-ui::tab_rail`. Persistent groups synchronize atomically to a standalone JSON state file (`tab-groups.json`) isolated from `config.toml` and scoped by Portable Distribution Mode.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Group IPC Contract | `crates/harbor-ipc/src/protocol.rs`, `codec.rs` | Versioned DTOs (`TabGroupDto`, `GroupIdDto`, group membership on `TabSummaryDto` / `WorkspaceTopologyDto`, and group CRUD/move/reorder/launch `ClientMessage` or `TabActionDto` variants) | Lossless duplex round-trip of group topology, collapse/persistent flags, and group actions between `harbor.exe` and `harbor-server.exe` |
| Authoritative Workspace & Persistence | `crates/harbor-server/src/workspace.rs` (+ group persistence module) | Validated group mutations, tilde-expanded `default_directory`, `harbor_config::is_portable_mode()` path resolution | Server-owned `TabGroup` topology, directory inheritance resolution on tab/profile spawn, empty-group retention, safe ungroup-on-delete, and atomic `~/.harbor/tab-groups.json` (or portable) state persistence |
| Client Projection, Commands & Popups | `crates/harbor-app/src/tab_manager.rs`, `tab_view.rs`, `command.rs`, `popups.rs`, `src/remote_session.rs` | Server `WorkspaceTopologyDto` snapshots, pointer/keyboard/palette commands | `TabUiState` group projection, `AppCommand` entries for group actions, and `PopupSlot`-exclusive state for the group context menu and create/edit overlay |
| Vertical Rail UI & Edge Drag | `crates/harbor-app-ui/src/tab_rail.rs`, `workspace.rs` | `TabUiState`, `TabUiController`, `ResolvedAppearance` / `ProductTokens` | `view!`-composed collapsible group headers, `+` button, `Compact` rail rendering, right-click context menu trigger, drag reorder/ungroup, and dwell hover-to-group merge highlight |

## End-to-End Tests

### E1 — Create group with default directory and inherit via group `+` and `Ctrl+T`
- **Given:** Harbor runs with `[shell].directory` configured to directory `A` and a group `Repo` created with `default_directory = "~/projects/repo"` (expanded to directory `B`).
- **When:** The user clicks `+` on group `Repo` to spawn a tab, and then presses `Ctrl+T` while that tab is active.
- **Then:** Both new tabs belong to group `Repo` and start in directory `B` (overriding `[shell].directory` `A` and `~`).

### E2 — Named Profile directory precedence vs. group fallback
- **Given:** Active tab is in group `Repo` (`default_directory = B`) and has usable local OSC 7 directory `C`. Two Named Profiles exist: `P1` with `directory = D` and `P2` with no `directory`.
- **When:** The user launches `P1` and `P2` from the profile chooser.
- **Then:** `P1` launches in `D` (profile `directory` wins), while `P2` launches in `B` (group `default_directory` takes precedence over OSC 7 `C` and `~`).

### E3 — Per-group persistence across `harbor-server` restart and Portable Mode isolation
- **Given:** Group `Temp` has `persistent = false` and group `Saved` has `persistent = true` with `default_directory = B`, each containing an open tab.
- **When:** `harbor-server` exits cleanly and starts again (tested in both installed `~/.harbor/` and Portable Distribution Mode with `harbor.portable`).
- **Then:** On restart, `Temp` is absent, `Saved` is restored as an empty group with `default_directory = B` and `persistent = true` ready for `+`, no shells are auto-relaunched, and `config.toml` is byte-for-byte untouched.

### E4 — Toggling persistence off removes persisted entry without closing live group
- **Given:** Group `Saved` (`persistent = true`) has active tabs and exists in `tab-groups.json`.
- **When:** The user toggles persistence off via the group right-click context menu.
- **Then:** `Saved` and its running tabs remain active in the live rail, and `Saved` is removed from `tab-groups.json` so a subsequent server restart does not restore it.

### E5 — Empty-group retention and safe ungroup-on-delete
- **Given:** Group `Work` contains two running tabs `T1` and `T2`.
- **When:** The user closes `T1` and `T2` via close buttons; separately, in a second group `Other` containing running tab `T3`, the user invokes Delete Group from the right-click menu.
- **Then:** `Work` remains visible as an empty group after `T2` closes; deleting `Other` moves `T3` to the ungrouped top-level area with its terminal session intact.

### E6 — Right-click group context menu and `PopupSlot` exclusivity
- **Given:** The user has an open Command Palette or search/confirmation popup, or no active popup.
- **When:** The user right-clicks a group header to open the group context menu, triggers Rename / Edit Default Directory, and saves changes.
- **Then:** Opening the context menu respects `PopupSlot` single-slot exclusivity ([ADR 0077](../adr/0077-extensible-exclusive-application-popups.md)), updates the group name/directory on the server, and dismisses cleanly on `Escape` or outside click.

### E7 — Edge-style hover-to-group and drag reorder/ungroup
- **Given:** Ungrouped tabs `T1` (with usable local OSC 7 directory `D`) and `T2` coexist with an existing group `G`.
- **When:** The user drags `T1` over `T2` and dwells past the merge threshold (~350ms) showing the merge highlight before releasing, then later drags `T1` out to the ungrouped region and into `G`.
- **Then:** Hover-release creates a new temporary (`persistent = false`) group containing `T1` and `T2` (with inferred directory `D` and basename/fallback title); dragging to ungrouped removes `T1` from that group, and dragging onto `G` moves `T1` into `G`.

### E8 — Client detach/reattach preserves full group topology
- **Given:** Multiple groups (collapsed and expanded, persistent and temporary) and ungrouped tabs exist in `harbor-server`.
- **When:** `harbor.exe` window closes (detaches) and a new `harbor.exe` attaches to the running `harbor-server`.
- **Then:** The newly attached client renders the exact same groups, member tabs, collapse states, and persistence toggles.

## Decisions

- **Choice:** Lightweight vertical Tab Groups inside the single `tab_rail` instead of multi-level Workspaces.
  - **Reason/source:** Preserves single-pane visibility across concurrent terminal/agent sessions and keeps `Compact` rail mode and shortcuts simple while giving future native Git UI a per-group directory context ([ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)).
- **Choice:** Per-group `persistent` toggle persisted to a dedicated `tab-groups.json` file (honoring Portable Mode), never mutating `config.toml` and never auto-relaunching shells.
  - **Reason/source:** Keeps `config.toml` clean and free of spurious watched reloads ([ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md)), respects portable isolation ([ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)), and lets each group opt into persistence independently ([ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)).
- **Choice:** `group default_directory` overrides `[shell].directory` and `~` for ordinary group launches, and acts as fallback after profile `directory` for Named Session Profiles.
  - **Reason/source:** Ensures group directory context actually takes effect when a user has a global `[shell].directory`, without breaking independent profile directories ([ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0122](../adr/0122-home-directory-launch-fallback-and-tilde-expansion.md)).

## Test Plan

- **IPC & Codec:** Round-trip tests in `crates/harbor-ipc` for all new `TabGroupDto` / `WorkspaceTopologyDto` / group action variants.
- **Server & Persistence:** Unit/integration tests in `crates/harbor-server` covering directory precedence, tilde expansion, missing-directory error visibility, empty-group retention, ungroup-on-delete, atomic `tab-groups.json` read/write, corrupt-file recovery, and Portable Mode isolation.
- **UI & Mounted Interaction:** Mounted `harbor-app-ui` tests covering group header collapse/expand, `Compact` rail mode, right-click context menu via `PopupSlot`, and pointer drag/dwell hover-to-group state transitions, plus `dx12-warp` GPU render smoke checks (`HARBOR_TEST_GPU=dx12-warp`).
- **Client-Server E2E & Docs:** `tests/client_server_e2e.rs` tests for reattach topology sync and server-restart persistence; bilingual user docs updated under `docs/app/` and `docs/zh-CN/app/` ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)); `scripts/dev/check_quick.ps1` passing.

## Out of Scope

- Separate multi-workspace switcher hiding non-active groups or scoping `Ctrl+1..9` per workspace.
- Auto-relaunching terminal shells/processes or restoring pane split layouts on `harbor-server` restart.
- Implementing the native Git UI itself.
- Cross-window tab dragging or multiple OS client windows.

## Future Evolution

- **Native Git integration:** A future native Git panel can bind directly to the active tab's group `default_directory` (falling back to the active session's usable local OSC 7 directory for ungrouped tabs) and surface lightweight branch/dirty indicators on group headers.
- **Optional group focus filter:** If tab counts grow large later, a view-level "focus current group" filter can be added without altering `TabGroup` topology or persistence.
