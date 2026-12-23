# Server & IPC Scratchpad Session Lifecycle

**Ticket ID:** T0001
**Source:** [Issue #296](https://github.com/wangjq4214/harbor/issues/296), [Spec 0080](../../spec/0080-floating-scratchpad-terminal.md)
**Status:** Todo

## Goal

Add server-owned single-window scratchpad session management in `harbor-server` and wire contracts in `harbor-ipc` so a live scratchpad PTY survives tab switches and client detach/reattach, cleanly terminates on close or shell exit, stays excluded from cold-start `workspace-state.json`, and promotes into a regular tab without interrupting the running process.

## Affected Surfaces

- `crates/harbor-ipc/src/lib.rs` — bump `PROTOCOL_VERSION` from `16` to `17`.
- `crates/harbor-ipc/src/protocol.rs` — add scratchpad summary/session representation on `WorkspaceTopologyDto` and client-to-server scratchpad lifecycle/promote action variants.
- `crates/harbor-server/src/workspace.rs`, `crates/harbor-server/src/workspace/topology.rs`, `crates/harbor-server/src/workspace/commands.rs`, `crates/harbor-server/src/workspace/session.rs` — own `scratchpad: Option<ServerSession>`, spawn with active-pane CWD fallback, handle PTY exit cleanup, promote to a regular `ServerTab`, and expose attention/unread/title updates.
- `crates/harbor-server/src/workspace_state.rs` & `crates/harbor-server/src/workspace/restore.rs` — ensure `scratchpad` is excluded from `workspace-state.json` persistence while promote-to-tab marks workspace state dirty.

## Approach

- Model `scratchpad: Option<ServerSession>` directly on `Workspace` rather than adding a pseudo-tab to `tabs` or `rail_order`, ensuring tab switching, pane trees, and `Broadcast Input` remain untouched.
- Reuse existing `ServerSession` spawn, resize, terminal input, output diffing, and attention/unread notification pipelines (`SessionIdDto`) so no duplicate terminal or PTY machinery is introduced.
- On open/ensure-scratchpad when `scratchpad` is `None`, launch using default `[shell]` settings and inherit the active pane's validated local CWD, falling back to `[shell].working_directory` → `~`.
- On promote-to-tab, move the live `ServerSession` out of `Workspace.scratchpad` into a newly created single-pane `ServerTab` appended to `rail_order`, activate that tab, broadcast `WorkspaceTopologyChanged`, and call `mark_workspace_state_dirty`.
- On explicit close or child shell exit, clean up the session cleanly and push updated topology so the frontend removes the floating window and corner pill.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** [T0002](./T0002-scratchpad-controller-commands-and-routing.md) (depends on `PROTOCOL_VERSION == 17` and scratchpad IPC/server handlers).
- **Coordination risks:** Bumping `PROTOCOL_VERSION` affects `src/ipc_client.rs` / `src/remote_session` exhaustive matches; keep protocol enums concise and update or coordinate directly with `T0002`.

## Acceptance

- [ ] `PROTOCOL_VERSION` is `17` and IPC round-trip tests pass for scratchpad topology and action DTOs.
- [ ] Opening the scratchpad creates a server-owned `ServerSession` outside `tabs`/`rail_order` inheriting active-pane local CWD (`[shell].working_directory` → `~` fallback).
- [ ] Switching tabs or detaching/reattaching a frontend client leaves the scratchpad `SessionIdDto` and PTY alive; closing or exiting the shell clears `Workspace.scratchpad`.
- [ ] Promoting to tab transfers the exact live `SessionIdDto` into a new active `ServerTab` without restarting the PTY, clears `Workspace.scratchpad`, and marks workspace state dirty.
- [ ] Cold-start `workspace-state.json` snapshots omit `scratchpad` while including promoted tabs.

## Out of Scope

- Floating window geometry, drag/resize state, and UI rendering (covered in `T0002` and `T0003`).
- Multiple scratchpads per window or cold-start scratchpad restoration.
