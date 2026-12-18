# Server Tab Group Model, Directory Inheritance, and IPC Contract

**Ticket ID:** T0001
**Source:** [Spec 0062](../../spec/0062-vertical-tab-groups.md) (`R1`, `R2`, `R3`, `R7`), [ADR 0123](../../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)
**Status:** Todo

## Goal

Establish server-authoritative `TabGroup` topology in `harbor-server`, propagate groups and membership over `harbor-ipc` into `harbor-app`, implement group directory inheritance precedence (with tilde expansion), and enforce empty-group retention and safe ungroup-on-delete.

## Affected Surfaces

- `crates/harbor-ipc/src/protocol.rs`, `codec.rs`: `GroupIdDto`, `TabGroupDto`, group list/membership fields on `WorkspaceTopologyDto` / `TabSummaryDto`, and group CRUD / move / reorder / group-launch actions on `TabActionDto` / `ClientMessage` (including `LaunchProfile` target group context).
- `crates/harbor-server/src/workspace.rs` (and workspace topology/session submodules): authoritative `TabGroup` storage, ordering alongside ungrouped tabs, directory inheritance resolution, empty-group retention, and safe ungroup-on-delete.
- `crates/harbor-config`: reuse/expose tilde expansion (`~`, `~/...`, `~\...`) for group `default_directory` per [ADR 0122](../../adr/0122-home-directory-launch-fallback-and-tilde-expansion.md).
- `crates/harbor-app/src/tab_manager.rs`, `tab_view.rs`, `command.rs`, `src/remote_session.rs`: client-side projection of groups (`TabUiState` / `TabSnapshot`), `Ctrl+T` / `TabCommand::New` active-group inheritance, and remote dispatch of group actions.

## Approach

- Model each group with `id`, `name`, `default_directory: Option<String>`, `collapsed: bool`, `persistent: bool` (default `false`), and ordered placement relative to ungrouped tabs and other groups.
- Resolve directory precedence centrally in `harbor-server` when spawning tabs:
  - Ordinary group tab (`NewInGroup` or `New` while active tab belongs to a group): `group default_directory` → `[shell].directory` → `~` → process `current_dir()`.
  - Named Session Profile launch: explicit launch dir → profile `directory` → active/target group `default_directory` → usable local OSC 7 dir → `~` → process `current_dir()`.
  - Fail visibly (surface error notice without silently substituting another directory) when an explicit or configured group `default_directory` is invalid or missing.
- Closing the last tab in a group leaves the group intact; deleting a group moves member tabs to ungrouped without terminating their PTY sessions.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0002, T0003.
- **Coordination risks:** T0002 extends the `TabGroup` mutation path with disk sync when `persistent == true`; keep `persistent: bool` and group ordering deterministic from the start.

## Acceptance

- [ ] `harbor-ipc` codec round-trip tests pass for all new `TabGroupDto`, `WorkspaceTopologyDto`, and group action variants.
- [ ] `harbor-server` unit/integration tests verify group CRUD, ungrouped coexistence, tilde-expanded group `default_directory`, ordinary `Ctrl+T` / group `+` precedence over `[shell].directory` and `~`, Named Profile `directory` precedence over group fallback, visible error on nonexistent group directory, empty-group retention on last-tab close, and safe ungroup-on-delete.
- [ ] `harbor-app` projects group state accurately on initial attach and `WorkspaceTopologyChanged` updates.

## Out of Scope

- Disk persistence of `persistent` groups (T0002).
- Visual rail headers, context menu UI, and drag-and-drop gestures (T0003, T0004).
