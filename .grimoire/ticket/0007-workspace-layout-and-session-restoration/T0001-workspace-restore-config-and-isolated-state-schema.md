# Workspace restore config and isolated state schema

**Ticket ID:** T0001
**Source:** [Spec 0076](../../spec/0076-workspace-layout-and-session-restoration.md), [ADR 0132](../../adr/0132-opt-in-workspace-layout-and-session-restoration.md), GitHub Issue #250
**Status:** Done

## Goal

Add the default-off `[workspace].restore_session` configuration toggle, isolated `workspace-state.json` path resolution (Installed, Portable, and Dev/NamedInstance), and a versioned atomic JSON persistence codec in `harbor-server` with a reserved optional `resume` slot for future #292 (`OSC 7577`).

## Affected Surfaces

- `crates/harbor-config/src/lib.rs`, `parse.rs`, `paths.rs`, and config tests
- `crates/harbor-server/src/workspace_state.rs` (new module, declared in `crates/harbor-server/src/lib.rs` / `main.rs` as appropriate)

## Approach

- Add `WorkspaceSettings { pub restore_session: bool }` (default `false`) to `Settings` and parse `[workspace].restore_session` in `crates/harbor-config/src/parse.rs` following existing field-recovery conventions (independent fallback on startup, strict validation on live reload).
- Add `WORKSPACE_STATE_FILENAME = "workspace-state.json"` and `workspace_state_path_in_dir` / `workspace_state_path_with` / `default_workspace_state_path` in `crates/harbor-config/src/paths.rs`, reusing `state_file_path_in_dir` so Installed, Portable ([ADR 0057](../../adr/0057-windows-installation-and-portable-isolation.md)), and Dev/NamedInstance ([ADR 0131](../../adr/0131-dev-and-named-instance-server-isolation.md)) paths match `tab-groups.json` and `window-state.json`.
- Mirror `crates/harbor-server/src/group_state.rs` in `crates/harbor-server/src/workspace_state.rs` using atomic temp-file write/sync/persist (`tempfile::Builder::new().tempfile_in(parent)`).
- Define versioned schema (`version: 1`) capturing groups (`id`, `name`, `default_directory`, `collapsed`, `persistent`), `rail_order`, tabs (`id`, `group_id`, `focused_pane`, `maximized_pane`, binary `PaneNode` split tree with axes and ratios), `active_tab`, and per-pane metadata (`pane_id`, `profile_id: Option<String>`, `cwd: Option<String>`, optional reserved `resume` field ignored by restoration).
- Validate structural integrity on load (schema version, finite clamped split ratios, unique IDs, no dangling tab/group/pane references). Missing file yields `None` silently; unreadable/malformed files log a warning and yield `None`.

## Dependencies and Coordination

- **Blocked by:** none.
- **Blocks:** `T0002` (needs config flag, path helpers, and codec types), `T0003` (needs config flag, path helpers, and loader/validation).
- **Coordination risks:** None for parallel edits inside this ticket set; keep `workspace_state.rs` independent of `harbor-ipc` wire types where schema stability benefits.

## Acceptance

- [x] `[workspace].restore_session` defaults to `false` when omitted, parses `true`/`false`, and handles invalid values with diagnostics consistent with `harbor-config`.
- [x] `workspace_state_path_in_dir` and `workspace_state_path_with` resolve `<home>/.harbor/workspace-state.json` (Installed), `<exe_dir>/workspace-state.json` (Portable), and `<home>/.harbor/instances/<instance_key>/workspace-state.json` (Dev/NamedInstance) without creating files.
- [x] `workspace_state.rs` round-trips populated snapshots (groups, `rail_order`, nested split trees/ratios, active tab, focused/maximized pane, `profile_id`, CWD, and optional reserved `resume` field) and empty snapshots atomically.
- [x] Missing file returns `None` silently; corrupted JSON, unsupported version, non-finite/out-of-range ratios, duplicate IDs, or dangling references log a warning and return `None`.
- [x] Schema intentionally omits environment variables, secrets, command history, and `broadcast_input`.

## Out of Scope

- Wiring snapshot capture into `ServerWorkspace` or `runtime.rs` (`T0002`).
- Cold-start restoration or fallback logic (`T0003`).
- Parsing or validating OSC 7577 payloads inside the reserved `resume` slot (#292).
