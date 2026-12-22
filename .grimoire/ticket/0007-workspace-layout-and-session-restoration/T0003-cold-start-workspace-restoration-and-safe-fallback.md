# Cold-start workspace restoration and safe fallback

**Ticket ID:** T0003
**Source:** [Spec 0076](../../spec/0076-workspace-layout-and-session-restoration.md), [ADR 0132](../../adr/0132-opt-in-workspace-layout-and-session-restoration.md), GitHub Issue #250
**Status:** Done

## Goal

Restore saved `workspace-state.json` on `harbor-server` cold startup when `[workspace].restore_session = true` and `workspace.is_empty()` without interfering with hot reattach, reconciling cleanly with `tab-groups.json`, enforcing safe CWD and missing-profile fallbacks with non-blocking notices, resetting `broadcast_input = false`, and adding end-to-end tests.

## Affected Surfaces

- `crates/harbor-server/src/workspace.rs`
- `crates/harbor-server/src/workspace/session.rs`
- `crates/harbor-server/src/workspace/topology.rs`
- `crates/harbor-server/src/runtime.rs`
- `crates/harbor-server/src/workspace/tests.rs` and/or `tests/client_server_e2e.rs`

## Approach

- Invoke cold-start restoration only when `settings.workspace.restore_session` is `true` and `workspace.is_empty()` (before `ensure_default_tab` creates a blank tab), ensuring hot reattach to a live `harbor-server` never triggers disk restoration.
- Reconcile loaded groups with groups already loaded from `tab-groups.json` ([ADR 0123](../../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)) by group ID so `persistent = true` groups are never duplicated; restore temporary groups that still own open tabs alongside top-level `rail_order`.
- Advance `next_group_id`, `next_tab_id`, and `next_pane_id` past all restored IDs so subsequent creations never collide.
- Reconstruct tabs, binary split trees (with validated ratios), `active_tab`, `focused_pane`, and `maximized_pane`, always setting `broadcast_input = false` ([ADR 0124](../../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)).
- For each pane, resolve its launch directory safely via `harbor_pty::local_directory` / `inspect_local_directory`: saved local CWD → `group.default_directory` → `[shell].working_directory` → user home `~` ([ADR 0122](../../adr/0122-home-directory-launch-fallback-and-tilde-expansion.md)).
- If a pane's `profile_id` exists in current `settings.profiles`, spawn using that profile definition (re-read from `config.toml`, honoring the resolved directory policy); if `profile_id` is missing, preserve the pane slot and split tree, launch default `[shell]` in the resolved directory, and queue a non-blocking `HostEffectDto::Notice` delivered to the attaching client.
- If restoration yields zero tabs (missing, empty, corrupt file, or empty snapshot), fall through to existing `ensure_default_tab` behavior.
- Ignore any populated reserved `resume` slot until #292 defines authentication and trust policy.

## Dependencies and Coordination

- **Blocked by:** `T0001` (config toggle, path helpers, loader/validator), `T0002` (`ServerSession.profile_id` and snapshot capture).
- **Blocks:** `T0004` (verification evidence, docs, and final gates).
- **Coordination risks:** Ensure `ensure_default_tab` does not overwrite a restored workspace on attach, and confirm queued startup notices flush cleanly after handshake without stealing focus.

## Acceptance

- [x] With `restore_session = false`, an existing `workspace-state.json` is ignored and cold startup opens a single fresh default tab.
- [x] Reopening `harbor.exe` against a live `harbor-server` hot-reattaches without re-spawning sessions; cold-starting `harbor-server` after `TrayQuit` restores groups, `rail_order`, tabs, split trees/ratios, active tab, focused pane, maximized pane, `profile_id`, and validated local CWDs.
- [x] `persistent = true` groups already in `tab-groups.json` are not duplicated; temporary groups with open tabs are restored in `rail_order`.
- [x] Missing/inaccessible saved CWD falls back through `group.default_directory` → `[shell].working_directory` → `~`.
- [x] Missing `profile_id` preserves the pane slot and split tree, launches default `[shell]`, and surfaces a non-blocking `HostEffectDto::Notice`.
- [x] `broadcast_input` always restores as `false`; reserved `resume` slot is safely ignored.
- [x] Malformed/unsupported `workspace-state.json` logs a warning and falls back cleanly to a single fresh default tab.
- [x] Integration/E2E tests verify hot reattach vs. cold quit/restart, Portable and Dev/NamedInstance `workspace-state.json` isolation, and empty-snapshot restart behavior.

## Out of Scope

- Implementing OSC 7577 verification/auto-resume (#292).
- Client window geometry restoration (`window-state.json`, [Spec 0075](../../spec/0075-window-geometry-and-state-persistence.md)).
- Multi-window restoration.
