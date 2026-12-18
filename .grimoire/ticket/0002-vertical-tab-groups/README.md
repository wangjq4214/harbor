# Vertical Tab Groups with Directory Context and Per-Group Persistence

**Source:** [Spec 0062](../../spec/0062-vertical-tab-groups.md), [ADR 0123](../../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)
**Ticket folder:** `.grimoire/ticket/0002-vertical-tab-groups/`
**Status:** Done

## Overview

Deliver lightweight vertical Tab Groups inside Harbor's single vertical `tab_rail` end to end:

- Server-authoritative `TabGroup` topology alongside top-level ungrouped tabs, synchronized over `harbor-ipc` across attach/reattach ([ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
- Group directory context (`default_directory` with tilde expansion) overriding `[shell].directory` and `~` for ordinary group launches and acting as fallback after Named Profile `directory` ([ADR 0106](../../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0122](../../adr/0122-home-directory-launch-fallback-and-tilde-expansion.md)).
- Independent per-group `persistent` toggle writing group definitions (never `config.toml`, never auto-relaunching shells) to `~/.harbor/tab-groups.json` or the Portable Mode directory ([ADR 0057](../../adr/0057-windows-installation-and-portable-isolation.md)).
- `view!`-composed vertical group headers, `Compact` mode support, `PopupSlot`-exclusive right-click group context menu and edit overlay ([ADR 0077](../../adr/0077-extensible-exclusive-application-popups.md), [ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md)).
- Edge-style drag-and-drop (reorder, drag into/out of groups, and dwell hover-to-group between ungrouped tabs).
- End-to-end verification and bilingual documentation ([ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md)).

## Delivery Surfaces

- IPC Protocol & Codec: `harbor-ipc` (`crates/harbor-ipc/src/protocol.rs`, `codec.rs`)
- Server Topology, Directory Resolution & Persistence: `harbor-server` (`crates/harbor-server/src/workspace.rs` and submodules), `harbor-config` (shared tilde/path helpers)
- Application Projection, Commands & Popups: `harbor-app` (`tab_manager.rs`, `tab_view.rs`, `command.rs`, `popups.rs`), `src/remote_session.rs`
- Vertical Rail UI & Drag Interaction: `harbor-app-ui` (`tab_rail.rs`, `workspace.rs`)
- Verification & Bilingual Docs: `tests/client_server_e2e.rs`, `crates/harbor-app-ui` tests, `docs/app/`, `docs/zh-CN/app/`

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Persisting and restoring `TabGroup` definitions requires the server-owned `TabGroup` model and identifiers defined in T0001. |
| T0001 | T0003 | Vertical rail headers, group actions, and the context menu depend on IPC DTOs, `TabUiState` projection, and server group mutations from T0001. |
| T0003 | T0004 | Edge-style drag-and-drop and hover-to-group depend on mounted group headers, tab rows, and group-membership UI dispatch from T0003. |
| T0002, T0003, T0004 | T0005 | Full E2E verification and bilingual user docs require persistence, context menu, and drag/hover-to-group behavior to be complete. |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0002, T0003 | Both rely on toggling `persistent` on a server group | T0001 introduces the `persistent: bool` field and IPC mutation command; T0002 implements server-side disk sync on mutation; T0003 wires the context menu item to dispatch that command. |
| T0003, T0004 | Both edit `crates/harbor-app-ui/src/tab_rail.rs` | Sequence T0004 after T0003 so drag/hover overlays build cleanly on top of the `view!`-composed group and tab row structure. |

## Recommended Order

1. Start with **T0001** (server `TabGroup` model, directory inheritance, and IPC contract).
2. Next run **T0002** (per-group persistence) and **T0003** (vertical rail group UI + right-click context menu) in parallel.
3. Follow T0003 with **T0004** (Edge-style drag-and-drop and hover-to-group).
4. Finish with **T0005** (full client-server E2E, WARP UI verification, bilingual user docs, and `check_quick.ps1`).

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-server-tab-group-model-and-ipc-contract.md](./T0001-server-tab-group-model-and-ipc-contract.md) | Server `TabGroup` topology, directory precedence, and IPC sync |
| T0002 | [T0002-per-group-persistence-state-file.md](./T0002-per-group-persistence-state-file.md) | Independent per-group persistence to `tab-groups.json` with portable isolation |
| T0003 | [T0003-vertical-tab-rail-groups-and-context-menu.md](./T0003-vertical-tab-rail-groups-and-context-menu.md) | Vertical rail group headers, `Compact` mode, and `PopupSlot` context menu |
| T0004 | [T0004-edge-style-tab-drag-and-hover-grouping.md](./T0004-edge-style-tab-drag-and-hover-grouping.md) | Edge-style drag reorder, ungroup/regroup, and dwell hover-to-group |
| T0005 | [T0005-verification-and-bilingual-docs.md](./T0005-verification-and-bilingual-docs.md) | Full client-server E2E, WARP verification, and bilingual user docs |
