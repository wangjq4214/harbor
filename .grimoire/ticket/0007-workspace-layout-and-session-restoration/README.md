# Workspace Layout Persistence and Session Restoration

**Source:** [Spec 0076](../../spec/0076-workspace-layout-and-session-restoration.md), [ADR 0132](../../adr/0132-opt-in-workspace-layout-and-session-restoration.md), GitHub Issue #250
**Ticket folder:** `.grimoire/ticket/0007-workspace-layout-and-session-restoration/`

## Overview

Deliver opt-in (`[workspace].restore_session = false` by default), server-owned cold-start workspace layout and session restoration using an isolated atomic `workspace-state.json` file alongside `tab-groups.json`, cleanly separated from hot reattach to live `harbor-server` sessions and client-owned `window-state.json` ([Spec 0075](../../spec/0075-window-geometry-and-state-persistence.md)). Restores groups (reconciled by ID with `tab-groups.json`), `rail_order`, tabs, binary pane split trees and ratios, active tab, focused/maximized pane, per-pane `profile_id`, and validated local `OSC 9;9` / `OSC 7` CWDs — without storing environment variables, secrets, or command history, and reserving an optional `resume` extension slot for future #292 (`OSC 7577`).

## Delivery Surfaces

- **Config & state schema (`harbor-config`, `harbor-server/src/workspace_state.rs`):** `[workspace].restore_session` TOML setting (default `false`), `WORKSPACE_STATE_FILENAME` and Installed/Portable/Dev-NamedInstance path helpers, and atomic versioned JSON codec with reserved optional `resume` slot and strict structural validation.
- **Capture & persistence lifecycle (`harbor-server/src/workspace*.rs`, `runtime.rs`):** Per-session `profile_id` tracking, snapshot capture (excluding env/secrets/history), debounced runtime persistence on topology/CWD mutations, synchronous flush on `TrayQuit`/`Shutdown`, and empty-snapshot write on last-tab close.
- **Cold-start restore & safety (`harbor-server/src/workspace*.rs`, `runtime.rs`):** Restore only on cold start when `restore_session = true` and `workspace.is_empty()`, `tab-groups.json` reconciliation, CWD fallback chain (`group.default_directory` → `[shell].working_directory` → `~`), missing-profile fallback to default `[shell]` with non-blocking `HostEffectDto::Notice`, `broadcast_input = false` reset, and E2E tests.
- **Verification & docs (`docs/verification/`, `docs/app/configuration.md`):** Windows lifecycle verification evidence, user documentation for implemented behavior only, and workspace quality gates.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Runtime capture and persistence rely on `[workspace].restore_session`, path helpers, and `workspace_state.rs` codec |
| T0001 | T0003 | Cold-start restoration relies on `[workspace].restore_session`, path helpers, and `workspace_state.rs` parser/validation |
| T0002 | T0003 | End-to-end persistence-to-restoration lifecycle requires `ServerSession.profile_id` tracking and snapshot capture |
| T0003 | T0004 | Windows lifecycle evidence, docs, and final quality gates verify the completed restoration implementation |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0002, T0003 | Shared files (`crates/harbor-server/src/workspace.rs`, `runtime.rs`, `workspace/session.rs`) | Sequence `T0002` before `T0003` so capture and debounce hooks land cleanly before cold-start restore integrates into startup |

## Recommended Order

1. `T0001` — Config toggle, isolated `workspace-state.json` path resolution, and atomic versioned JSON codec.
2. `T0002` — `ServerSession.profile_id` tracking, snapshot capture, debounced runtime writes, clean-shutdown flush, and empty-snapshot on last-tab close.
3. `T0003` — Cold-start restoration, `tab-groups.json` reconciliation, safe CWD/profile fallback with non-blocking notice, `broadcast_input = false`, and E2E tests.
4. `T0004` — Windows lifecycle verification evidence under `docs/verification/`, user documentation updates, and repo quality gates.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-workspace-restore-config-and-isolated-state-schema.md](./T0001-workspace-restore-config-and-isolated-state-schema.md) | Opt-in `[workspace].restore_session` config, isolated `workspace-state.json` path helpers, and atomic versioned JSON codec with reserved `resume` slot |
| T0002 | [T0002-server-workspace-capture-debounced-and-shutdown-persistence.md](./T0002-server-workspace-capture-debounced-and-shutdown-persistence.md) | `ServerSession.profile_id` tracking, safe snapshot capture, debounced runtime writes, clean-shutdown flush, and empty snapshot on last-tab close |
| T0003 | [T0003-cold-start-workspace-restoration-and-safe-fallback.md](./T0003-cold-start-workspace-restoration-and-safe-fallback.md) | Cold-start workspace restoration separated from hot reattach, `tab-groups.json` reconciliation, CWD/profile safe fallback with notice, `broadcast_input = false`, and E2E tests |
| T0004 | [T0004-windows-lifecycle-verification-docs-and-quality-gates.md](./T0004-windows-lifecycle-verification-docs-and-quality-gates.md) | Windows lifecycle verification evidence, updated user docs for implemented behavior, and passing quality gates |
