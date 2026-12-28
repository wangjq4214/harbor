# Opt-In Workspace Layout Persistence and Cold-Start Session Restoration

**Status:** Active
**Date:** 2026-12-22
**Applies to:** `crates/harbor-server/src/workspace_state.rs`, `crates/harbor-server/src/workspace/restore.rs`, `crates/harbor-server/src/workspace/persistence.rs`
**Enforced by:** `crates/harbor-server/src/workspace/tests.rs`, `tests/client_server_e2e.rs`
**Revisit when:** Workspace session restoration becomes enabled by default or merges into config.toml / window-state.json.
**Extends:** [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](./0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0131](./0131-dev-and-named-instance-server-isolation.md)

## Context

Under [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), closing the `harbor.exe` window detaches the frontend while live terminal sessions remain resident in `harbor-server.exe`. Reopening `harbor.exe` hot-reattaches to those live sessions. However, once `harbor-server.exe` exits cleanly (via tray Quit / `--quit-server`) or terminates unexpectedly, all tabs, pane split trees, ratios, active focus, and per-pane working directories are lost.

Harbor already persists two orthogonal slices of state in dedicated isolated JSON files:
- `tab-groups.json` ([ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md)) stores only `persistent = true` group definitions without auto-launching shells.
- `window-state.json` (Issue #338) is client-owned inside `harbor.exe` and stores single-window bounds and maximized state.

Issue #250 requires explicit, safe workspace layout and session restoration without replaying untrusted environment variables, secrets, or command history, and without mixing mutable session state into user-authored `config.toml`. Related issue #292 (OSC 7577 Program Resume Protocol) is still open and must integrate cleanly later without blocking #250.

## Decision

- **Separate hot reattach from cold-start restoration:**
  - Reopening `harbor.exe` while `harbor-server.exe` is alive continues to hot-reattach to live sessions without touching disk restoration.
  - Saved layout restoration runs only when `harbor-server.exe` cold-starts with an empty workspace (`workspace.is_empty()`).
- **Explicit opt-in configuration gate (default off):**
  - Gate persistence and cold-start restoration behind `[workspace].restore_session` in `config.toml`, defaulting to `false` so clean-slate startup remains the default until opted in.
- **Dedicated server-owned `workspace-state.json` with instance isolation:**
  - Store workspace snapshots in a versioned, atomically written JSON file (`workspace-state.json`) owned by `harbor-server.exe` beside `tab-groups.json`, following identical path isolation:
    - Installed mode: `~/.harbor/workspace-state.json`
    - Portable mode (`harbor.portable`, [ADR 0057](./0057-windows-installation-and-portable-isolation.md)): `<exe_dir>/workspace-state.json`
    - Non-portable dev, named instance, or raw-pipe override ([ADR 0131](./0131-dev-and-named-instance-server-isolation.md)): `~/.harbor/instances/<instance_key>/workspace-state.json`
  - Never mutate `config.toml` or trigger configuration reload when saving workspace state.
  - Leave OS window geometry and maximized state client-owned in `window-state.json` (Issue #338).
- **Reconcile with `tab-groups.json` on cold start:**
  - Match persisted `persistent = true` groups by group ID so groups already loaded from `tab-groups.json` ([ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md)) are never duplicated.
  - Restore temporary groups that still own open tabs alongside top-level `rail_order`, active tab, focused pane, maximized pane, and binary split tree ratios.
- **Persistence cadence and empty-snapshot semantics:**
  - Write debounced runtime updates after topology or validated CWD changes so unexpected server exits lose minimal layout state, plus a synchronous flush on clean `harbor-server` shutdown (`TrayQuit` / `Shutdown`).
  - Closing all tabs persists an empty snapshot so the next cold start opens a fresh default tab rather than resurrecting intentionally closed tabs.
- **Security, safety, and forward compatibility for #292:**
  - Never persist resolved environment variables, secrets, or command history.
  - Store only each pane's `profile_id` (re-resolved from the current `config.toml` on restore) and validated local CWD metadata (`OSC 9;9` / `OSC 7` validated through `harbor_pty::local_directory` per [ADR 0128](./0128-osc99-working-directory-and-active-pane-inheritance.md)).
  - Always reset `broadcast_input` to `false` on restore ([ADR 0124](./0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)) so restored sessions never start mirroring keystrokes unexpectedly.
  - Reserve an optional `resume` extension slot in the versioned schema for future authenticated OSC 7577 program-resume descriptors (#292), ignored until #292 implements verification and trust policy.
- **Safe degradation on missing or invalid state:**
  - Missing or inaccessible saved CWD falls back in order: `group.default_directory` → `[shell].working_directory` → user home `~` ([ADR 0122](./0122-home-directory-launch-fallback-and-tilde-expansion.md)).
  - Missing `profile_id` falls back to default `[shell]` in the resolved directory, preserves the pane slot and split layout, and emits a non-blocking notice.
  - Missing, unreadable, or malformed `workspace-state.json` logs a warning (for unreadable/malformed) and falls back cleanly to a fresh default tab without blocking startup.

## Consequences

- Users who opt into `[workspace].restore_session = true` recover their single-window tab/group/pane layout, profile associations, and local working directories across full `harbor-server` shutdowns and unexpected exits, without compromising clean-slate defaults or hot reattach.
- Keeping `workspace-state.json`, `tab-groups.json`, and `window-state.json` separate preserves server/client ownership boundaries ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)) and zero `harbor-ipc` wire-protocol churn.
- Re-resolving `profile_id` from current `config.toml` and excluding environment variables, secrets, and history avoids credential leakage and stale-command replay, while leaving a clean optional `resume` slot for #292.
- Requires `ServerSession` to retain its originating `profile_id: Option<ProfileId>` and requires `harbor-server` to debounce runtime disk writes and flush synchronously on shutdown.
