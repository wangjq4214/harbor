# Workspace Layout Persistence and Session Restoration

**Spec ID:** 0076
**Status:** Draft
**Date:** 2026-12-22
**Sources:** GitHub Issue #250, `grimoire-refine` conversation handoff (2026-12-22), [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md), [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0122](../adr/0122-home-directory-launch-fallback-and-tilde-expansion.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md), [Spec 0056](./0056-pane-workspace.md), [Spec 0075](./0075-window-geometry-and-state-persistence.md); affected surfaces: `crates/harbor-config/src/lib.rs`, `crates/harbor-config/src/parse.rs`, `crates/harbor-config/src/paths.rs`, `crates/harbor-server/src/workspace_state.rs`, `crates/harbor-server/src/workspace.rs`, `crates/harbor-server/src/workspace/session.rs`, `crates/harbor-server/src/workspace/topology.rs`, `crates/harbor-server/src/runtime.rs`

## Requirements

- **Separate hot reattach from cold-start session restoration:**
  - Reopening `harbor.exe` while `harbor-server.exe` is alive continues to hot-reattach to live background sessions without triggering disk restoration ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
  - Saved layout restoration runs only when `harbor-server.exe` cold-starts with no active sessions (`workspace.is_empty()`).
- **Explicit opt-in configuration toggle (disabled by default):**
  - Expose `[workspace].restore_session` in `config.toml`, defaulting to `false`, so clean-slate startup remains the default unless the user opts in.
  - When `restore_session = false`, cold startup opens a fresh default tab and ignores any existing `workspace-state.json`.
- **Single-window server-owned layout and launch-metadata capture:**
  - Persist the complete server-owned topology needed to reconstruct the previous session layout as fresh shells:
    - Tab groups (`id`, `name`, `default_directory`, `collapsed`, `persistent`) and top-level `rail_order`.
    - Tabs (`id`, optional `group_id`, `focused_pane`, optional `maximized_pane`, binary `PaneNodeDto` split tree with axes and split ratios).
    - `active_tab`.
    - Per-pane `profile_id` (`Option<ProfileId>`) identifying the originating `Named Session Profile`, if any.
    - Per-pane last validated local working directory (`OSC 9;9` / `OSC 7` metadata validated via `harbor_pty::local_directory` per [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md)).
  - Leave OS window geometry and maximized state client-owned in `window-state.json` ([Spec 0075](./0075-window-geometry-and-state-persistence.md)).
- **Dedicated isolated `workspace-state.json` storage:**
  - Store snapshots in a versioned, atomically written JSON file (`workspace-state.json`) beside `tab-groups.json` without mutating `config.toml` or triggering config reload:
    - Installed mode: `~/.harbor/workspace-state.json`
    - Portable mode (`harbor.portable`, [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)): `<exe_dir>/workspace-state.json`
    - Non-portable dev, named instance, or raw-pipe override ([ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md)): `~/.harbor/instances/<instance_key>/workspace-state.json`
- **Debounced runtime persistence, clean-shutdown flush, and empty-snapshot semantics:**
  - When `restore_session = true`, schedule debounced runtime persistence after topology or validated CWD changes so unexpected server exits preserve recent layout state.
  - Flush synchronously on clean `harbor-server` shutdown (`TrayQuit` / `Shutdown`).
  - Closing all tabs persists an empty snapshot so the next cold start opens a fresh default tab instead of resurrecting intentionally closed tabs.
- **Reconcile with `tab-groups.json` on cold start:**
  - Match persisted `persistent = true` groups by group ID so groups already loaded from `tab-groups.json` ([ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)) are never duplicated.
  - Restore temporary groups that still own open tabs alongside top-level `rail_order`.
- **Safe degradation on missing directories, missing profiles, or invalid state:**
  - If a pane's saved local CWD is missing or inaccessible, fall back in order: `group.default_directory` → `[shell].working_directory` → user home `~` ([ADR 0122](../adr/0122-home-directory-launch-fallback-and-tilde-expansion.md)).
  - If a pane's saved `profile_id` is absent from the current `config.toml`, preserve the pane slot and split tree, launch the default `[shell]` in the resolved fallback directory, and emit a non-blocking notice (`HostEffectDto::Notice`).
  - Missing `workspace-state.json` silently falls back to a fresh default tab. Unreadable or malformed JSON logs a warning and falls back cleanly without blocking startup.
  - Save failures are logged and never crash or block `harbor-server` shutdown.
- **Security and safety invariants:**
  - Never persist resolved environment variables, secrets, or command history.
  - Always restore `broadcast_input` as `false` ([ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)).
  - Reserve an optional `resume` extension slot per pane in the versioned JSON schema for future authenticated OSC 7577 Program Resume Protocol descriptors (#292); do not parse or execute unverified payloads until #292 ships.
- **Documentation and verification:**
  - Record focused unit/integration tests and Windows lifecycle evidence under `docs/verification/`.
  - Update user documentation (`docs/app/configuration.md` and workspace docs) only for implemented and evidenced behavior.

## Solution

Keep workspace layout persistence server-owned inside `harbor-server.exe` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md)), requiring zero `harbor-ipc` wire-protocol changes. Reuse `harbor-config/src/paths.rs` helpers (mirroring `tab-groups.json` and `window-state.json`) to resolve Installed, Portable, and Dev/NamedInstance paths, and mirror `crates/harbor-server/src/group_state.rs` for atomic versioned JSON persistence via `tempfile`.

Track `profile_id: Option<ProfileId>` on `ServerSession` when spawned from a `Named Session Profile`, capture topology + profile ID + validated local CWD on demand into a `PersistedWorkspace` snapshot, debounce disk writes during runtime mutations, and flush synchronously on `TrayQuit` / `Shutdown`. On cold start when `restore_session = true` and `workspace.is_empty()`, load `workspace-state.json`, reconcile groups with those already restored from `tab-groups.json`, spawn panes with the safe CWD/profile fallback chains while forcing `broadcast_input = false`, and queue any missing-profile notices for delivery via `HostEffectDto::Notice` when a client attaches.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Config & state path resolution | `crates/harbor-config` (`lib.rs`, `parse.rs`, `paths.rs`) → `harbor-server` | TOML `[workspace].restore_session`, config directory, optional `instance_key` | Validated `WorkspaceSettings.restore_session` (default `false`) and isolated `workspace-state.json` path without creating files |
| Workspace state codec | `crates/harbor-server/src/workspace_state.rs` → `ServerWorkspace` | Versioned JSON path and `PersistedWorkspace` snapshot (with optional reserved `resume` slot) | Atomic temp-file write/sync/persist, strict structural validation, and non-fatal empty/`None` fallback on missing/corrupt input |
| Session metadata & persistence cadence | `ServerWorkspace` (`workspace.rs`, `session.rs`, `topology.rs`) + `runtime.rs` | Session spawn `profile_id`, topology/CWD mutations, shutdown signal (`TrayQuit`/`Shutdown`) | `ServerSession.profile_id`, debounced runtime saves, synchronous shutdown flush, and empty snapshot on last-tab close |
| Cold-start restoration & notice delivery | `ServerWorkspace` + `runtime.rs` → `Harbor Client` | Loaded `PersistedWorkspace`, current `Settings` (profiles & `[shell]`), `tab-groups.json` groups | Reconciled groups/tabs/split trees with `broadcast_input = false`, safe CWD/profile fallbacks, and queued non-blocking `HostEffectDto::Notice` |

## End-to-End Tests

### Default opt-out preserves clean-slate startup
- **Given:** `[workspace].restore_session` is omitted or explicitly `false`, and a non-empty `workspace-state.json` exists on disk.
- **When:** `harbor-server` cold-starts and `harbor.exe` attaches.
- **Then:** `harbor-server` ignores `workspace-state.json` and opens a single fresh default tab.

### Hot reattach is separated from cold-start restoration
- **Given:** `restore_session = true` and a live `harbor-server` holds multiple tabs with active terminal output.
- **When:** `harbor.exe` closes (detaches) and reopens while `harbor-server` stays alive.
- **Then:** `harbor.exe` hot-reattaches to the live sessions without re-spawning shells or overwriting running buffers. When `harbor-server` is then exited via tray Quit and cold-started, the saved layout is restored as fresh sessions.

### Full layout, profile ID, and validated local CWD restoration
- **Given:** `restore_session = true` with multiple tabs, a tab group, a horizontal/vertical split with custom ratio, a focused/maximized pane, a pane launched from a `Named Session Profile`, and validated local `OSC 9;9` / `OSC 7` CWDs.
- **When:** `harbor-server` shuts down cleanly and cold-starts again.
- **Then:** All tabs, group membership, `rail_order`, split tree axes/ratios, active tab, focused pane, and maximized pane match the saved state; panes launch using their current `Named Session Profile` definition and validated local CWD.

### Debounced runtime save and empty snapshot on last-tab close
- **Given:** `restore_session = true` and a multi-tab workspace has settled after topology/CWD updates.
- **When:** (a) `harbor-server` terminates without a clean shutdown signal, OR (b) the user closes every tab and then restarts `harbor-server`.
- **Then:** Case (a) restores the latest debounced snapshot on next cold start. Case (b) persisted an empty snapshot so the next cold start opens a single fresh default tab.

### Safe degradation on missing CWD, missing profile, and corrupted state
- **Given:** `restore_session = true` and `workspace-state.json` references a deleted CWD and a removed `profile_id` (or contains malformed JSON / unsupported schema version).
- **When:** `harbor-server` cold-starts and `harbor.exe` attaches.
- **Then:** Missing CWD falls back through `group.default_directory` → `[shell].working_directory` → `~`. Missing `profile_id` preserves the pane slot and split tree, spawns default `[shell]`, and surfaces a non-blocking notice. Malformed JSON logs a warning and opens a fresh default tab.

### Reconciliation with `tab-groups.json`
- **Given:** `restore_session = true`, a `persistent = true` group exists in `tab-groups.json`, and a temporary group (`persistent = false`) holds an open tab when `harbor-server` shuts down.
- **When:** `harbor-server` cold-starts.
- **Then:** The persistent group appears exactly once (matched by group ID without duplication), the temporary group with its open tab is restored, and `rail_order` preserves their relative ordering.

### Security, broadcast reset, and instance isolation
- **Given:** `restore_session = true`, a multi-pane tab has `broadcast_input = true`, a shell has custom environment variables/secrets and command history, and a Portable or Dev/NamedInstance server runs alongside Installed Harbor.
- **When:** `workspace-state.json` is written and restored.
- **Then:** No environment variables, secrets, or command history appear in `workspace-state.json`; `broadcast_input` restores as `false`; Portable writes only `<exe_dir>/workspace-state.json` and Dev/NamedInstance writes only `~/.harbor/instances/<instance_key>/workspace-state.json` without mutating `~/.harbor/workspace-state.json` or `config.toml`.

## Decisions

- **Choice:** Separate `workspace-state.json` (server-owned) from `tab-groups.json` (server-owned persistent groups) and `window-state.json` (client-owned window geometry), with zero `harbor-ipc` protocol changes.
  - **Reason/source:** Confirmed during `grimoire-refine` discussion (2026-12-22); aligns with [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [Spec 0075](./0075-window-geometry-and-state-persistence.md), and [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md).
- **Choice:** Opt-in `[workspace].restore_session` defaulting to `false`.
  - **Reason/source:** Issue #250 comment (2026-12-21) and [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md).
- **Choice:** Scope #250 to single-window layout + `profile_id` + validated local CWD, reserving an optional `resume` extension slot in the schema for future #292 (`OSC 7577`).
  - **Reason/source:** Confirmed during `grimoire-refine` discussion (2026-12-22); #292 remains open and requires separate cryptographic verification and trust policy.
- **Choice:** Debounced runtime persistence + synchronous clean-shutdown flush; closing all tabs persists an empty snapshot.
  - **Reason/source:** Confirmed during `grimoire-refine` discussion (2026-12-22); minimizes state loss on unexpected exits while respecting explicit tab closures.
- **Choice:** Missing CWD falls back `group.default_directory` → `[shell].working_directory` → `~`; missing `profile_id` falls back to default `[shell]` in the resolved directory with a non-blocking notice.
  - **Reason/source:** Confirmed during `grimoire-refine` discussion (2026-12-22); extends [ADR 0122](../adr/0122-home-directory-launch-fallback-and-tilde-expansion.md) and [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md).

**Provisional assumptions (low-risk, reversible):**
- Debounce interval for runtime topology/CWD writes (e.g., on the order of 500 ms–1 s, tunable during implementation) coalesced inside `harbor-server`'s event loop.
- Exact JSON field names and schema version integer (`version: 1`) mirroring `group_state.rs` style and atomic `tempfile::Builder::new().tempfile_in(parent)` + `sync_all()` + `persist()`.
- Pending missing-profile notices recorded during cold start are flushed to the first attaching client via the existing `HostEffectDto::Notice`.

## Test Plan

- **Unit tests (`harbor-config`, `harbor-server`):**
  - `[workspace].restore_session` parsing (omitted defaults to `false`, `true`/`false`, invalid value fallback/diagnostic).
  - Path resolution for Installed, Portable (`harbor.portable`), and Dev/NamedInstance/raw-pipe `instance_key`.
  - `workspace_state.rs` round-trip serialization (including split trees/ratios, optional `resume` slot preserved/ignored safely, empty snapshot, malformed JSON, unsupported version, duplicate/dangling IDs, non-finite/out-of-range ratios).
  - Debounced runtime write scheduling, synchronous shutdown flush, and empty-snapshot write on last-tab close.
  - Group reconciliation with `tab-groups.json` (no duplication of `persistent = true` groups, retention of temporary groups with tabs, `rail_order` fidelity).
  - CWD fallback chain, missing-profile fallback with notice, `broadcast_input = false` reset, and absence of env/secrets/command history in serialized output.
- **Integration / E2E tests:**
  - `harbor-server` hot reattach vs. cold quit + restart with `restore_session = false` and `restore_session = true`.
  - Portable and Dev/NamedInstance `workspace-state.json` isolation test.
- **Windows manual verification evidence:**
  - Record under `docs/verification/` covering detach/reattach vs. tray Quit/restart, missing directory/profile fallback, and instance isolation.
- **Quality gates:**
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`

## Out of Scope

- Implementing the OSC 7577 Program Resume Protocol parser, HMAC verification, trust allowlist, or agent auto-resume execution (tracked separately in #292).
- Window position, size, monitor clamping, and maximized state persistence (owned by `window-state.json` in [Spec 0075](./0075-window-geometry-and-state-persistence.md)).
- Multi-window workspace restoration (current architecture is single attached window per [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
- Automatic replay of untrusted environment variables, secrets, or command history.
- Manual "Save workspace" / "Clear saved workspace" UI commands or command-palette entries unless requested separately.

## Future Evolution

- **#292 OSC 7577 Program Resume Protocol:** Populate each pane's reserved optional `resume` schema slot with authenticated, allowlist-checked resume descriptors once #292 implements token injection, HMAC validation, and user trust policy.
- **Multi-window support:** If [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md) expands beyond a single attached window, extend the schema to key layout trees by window ID and coordinate with client window geometry.
