# Server workspace capture, debounced and shutdown persistence

**Ticket ID:** T0002
**Source:** [Spec 0076](../../spec/0076-workspace-layout-and-session-restoration.md), [ADR 0132](../../adr/0132-opt-in-workspace-layout-and-session-restoration.md), GitHub Issue #250
**Status:** Done

## Goal

Retain each session's originating `profile_id`, capture safe server-owned `PersistedWorkspace` snapshots (never storing env, secrets, or command history), persist debounced runtime updates after topology or validated CWD changes, flush synchronously on clean `harbor-server` shutdown, and persist an empty snapshot when all tabs are closed.

## Affected Surfaces

- `crates/harbor-server/src/workspace.rs`
- `crates/harbor-server/src/workspace/session.rs`
- `crates/harbor-server/src/workspace/topology.rs`
- `crates/harbor-server/src/workspace/commands.rs` (where named profile launches spawn sessions)
- `crates/harbor-server/src/runtime.rs`

## Approach

- Add `profile_id: Option<ProfileId>` to `ServerSession`, populated only when spawned from a `Named Session Profile` (ordinary default-shell or raw override launches record `None`).
- Store `workspace_state_path: Option<PathBuf>` in `ServerWorkspace` resolved via `harbor_config::workspace_state_path_in_dir(config_dir, instance_key)` beside `group_state_path`.
- Implement snapshot extraction on `ServerWorkspace` reading only topology, `profile_id`, and validated local CWD (`harbor_pty::local_directory` check / stored `WorkingDirectoryMetadata` local path). Never read or serialize shell env, secrets, scrollback, or command history.
- Track a dirty flag and debounce deadline inside `harbor-server`'s event loop (gated by `settings.workspace.restore_session`). Mark dirty on topology mutations (tab/group create/close/reorder/collapse/update, split/ratio/focus/maximize changes) and validated local CWD updates.
- Flush synchronously via `save_persisted_workspace` on `ServerControl::TrayQuit` and `ServerControl::Shutdown`, and also save an empty snapshot when the last tab closes so the next cold start opens a fresh default tab.
- Log save failures as warnings without crashing or blocking `harbor-server` shutdown. Never mutate `config.toml`.

## Dependencies and Coordination

- **Blocked by:** `T0001` (`[workspace].restore_session`, path helpers, and `workspace_state.rs` codec).
- **Blocks:** `T0003` (cold-start restoration consumes captured snapshots and `ServerSession.profile_id`).
- **Coordination risks:** Touches `workspace.rs` and `runtime.rs`, which `T0003` will also update; keep `T0002` focused on capture and write scheduling.

## Acceptance

- [x] When `restore_session = false`, runtime mutations and shutdown do not write `workspace-state.json`.
- [x] When `restore_session = true`, topology and validated local CWD changes coalesce through debounced saves without writing on every PTY output chunk.
- [x] Clean `TrayQuit` / `Shutdown` flushes any pending dirty state synchronously before exiting; write errors are logged and never block exit.
- [x] Closing all tabs writes an empty snapshot (when `restore_session = true`) rather than keeping the previous non-empty layout.
- [x] `ServerSession.profile_id` is recorded for `Named Session Profile` launches and captured in `workspace-state.json`, while resolved environment variables, secrets, command history, and `broadcast_input = true` never appear in the persisted file.
- [x] Unit tests cover snapshot extraction, debounce coalescing, opt-out silence, shutdown flush, and empty snapshot on last-tab close.

## Out of Scope

- Reading or restoring `workspace-state.json` on startup (`T0003`).
- Changing `harbor-ipc` wire protocol or client-owned `window-state.json`.
- Writing manual Save/Clear workspace commands.
