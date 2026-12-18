# Per-Group Persistence State File with Portable Isolation

**Ticket ID:** T0002
**Source:** [Spec 0062](../../spec/0062-vertical-tab-groups.md) (`R4`), [ADR 0123](../../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0057](../../adr/0057-windows-installation-and-portable-isolation.md)
**Status:** Done

## Goal

Persist groups that have `persistent = true` independently to a dedicated `tab-groups.json` state file (respecting Portable Distribution Mode), restore them as empty groups on `harbor-server` startup, and guarantee `config.toml` is never modified and shells are never auto-relaunched.

## Affected Surfaces

- `crates/harbor-server` (new group-state persistence helper and `ServerWorkspace` integration): state path resolution (`~/.harbor/tab-groups.json` vs. executable directory when `harbor_config::is_portable_mode()` is true), atomic temp-file + rename writes, and startup loading.
- `crates/harbor-server/src/workspace.rs`: trigger state sync on creation/edit/reorder/collapse/delete/toggle of any `persistent = true` group (and removal when `persistent` toggles to `false`).

## Approach

- Serialize only persisted group definitions (`id`, `name`, `default_directory`, `collapsed`, relative order among persisted groups). Omit transient `persistent = false` groups and tab/PTY instances.
- When `persistent` is toggled from `true` to `false`, remove that group from `tab-groups.json` while keeping the live group and all its tabs open in `ServerWorkspace`.
- On startup, missing `tab-groups.json` initializes cleanly with zero groups; malformed or unreadable JSON logs a diagnostic warning and starts cleanly without crashing `harbor-server` or touching `config.toml`.
- Keep `next_group_id` monotonic above restored persisted group IDs to prevent ID collisions with newly created runtime groups.

## Dependencies and Coordination

- **Blocked by:** T0001 (requires `TabGroup` model, `GroupId`, and `persistent` flag in `ServerWorkspace`).
- **Blocks:** T0005.
- **Coordination risks:** T0003 exposes the UI toggle for `persistent`; coordinate via the `TabActionDto` / `ClientMessage` contract established in T0001.

## Acceptance

- [ ] Groups with `persistent = true` survive `harbor-server` restart as empty groups preserving `name`, `default_directory`, `collapsed`, and order, without auto-relaunching terminal shells.
- [ ] Groups with `persistent = false` are excluded from `tab-groups.json` and absent after server restart.
- [ ] Toggling `persistent` off removes the group from `tab-groups.json` while keeping the live runtime group and its tabs intact.
- [ ] `config.toml` bytes remain unmodified across all group persistence operations, and Portable Mode (`harbor.portable`) reads/writes only beside the executable without touching `~/.harbor/`.
- [ ] Missing or corrupted `tab-groups.json` recovers gracefully without crashing `harbor-server`.

## Out of Scope

- Restoring open tabs, split pane trees, or terminal scrollback across server restarts.
- UI context menu wiring (T0003).
