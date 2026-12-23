# Pane Maximize UI Affordances and Drag Rearrangement

**Source:** [Issue #297](https://github.com/wangjq4214/harbor/issues/297), [Spec 0078](../../spec/0078-pane-maximize-ui-and-drag-rearrangement.md), [ADR 0135](../../adr/0135-pane-maximize-affordances-and-drag-rearrangement.md)
**Ticket folder:** `.grimoire/ticket/0008-pane-maximize-ui-and-drag-rearrangement/`

## Overview

Delivers discoverable, mouse-friendly pane maximization (per-pane top-center liquid-glass hover pill on multi-pane tabs only, persistent maximized status pill, tab-rail zoomed badge, resolved `Ctrl+Shift+M` shortcut hints), auto-restore semantics on pane topology/navigation/resize commands, and drag-to-rearrange via the top-center translucent indicator bar (within-tab center swap / edge dock split, plus cross-tab detach to new tab/group or horizontal merge onto another tab). Preserves `Broadcast Input` safety ([ADR 0124](../../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)), live session/PTY identity, and `Workspace Session Persistence` ([ADR 0132](../../adr/0132-opt-in-workspace-layout-and-session-restoration.md)).

## Delivery Surfaces

- `crates/harbor-ipc` — `PROTOCOL_VERSION` bump (from `15`) and extended `PaneActionDto` variants for targeted maximize/close and server-authoritative pane rearrange/detach/merge.
- `crates/harbor-server` — `workspace/pane_tree.rs` and `workspace/topology.rs` auto-restore, targeted actions, swap/edge-dock tree transforms, detach/merge, broadcast shutoff, and dirty persistence marking.
- `crates/harbor-app` — `command.rs` availability updates, pane drag controller, and command/tooltip helpers.
- `crates/harbor-app-ui` — per-pane top-center hover pill, maximized status pill, `tab_rail` zoomed badge, drag gesture & drop-zone preview overlays, and UI/GPU tests.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Hover pill Maximize/Restore and Close buttons target specific panes via the targeted `PaneActionDto` contract and rely on auto-restore semantics from T0001. |
| T0002 | T0003 | Drag-to-rearrange attaches to the multi-pane top-center translucent indicator bar built in T0002 and extends the same `PaneActionDto` / `workspace.rs` surface. |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001, T0003 | Shared `crates/harbor-ipc/src/protocol.rs` (`PaneActionDto`, `PROTOCOL_VERSION`) and `crates/harbor-server/src/workspace/topology.rs` | Sequence T0001 before T0003 (if implemented in a single branch/release, consider a single `PROTOCOL_VERSION` bump to avoid churn). |
| T0002, T0003 | Shared `crates/harbor-app-ui/src/workspace.rs` and `crates/harbor-app-ui/src/tab_rail.rs` | Build indicator bar container in T0002 with a clean pointer/drag attachment point consumed by T0003. |

## Recommended Order

`T0001` → `T0002` → `T0003` (strictly linear along the real blocking edges above).

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-maximize-auto-restore-and-targeted-pane-actions.md](./T0001-maximize-auto-restore-and-targeted-pane-actions.md) | Auto-restore on pane commands, updated `AvailabilityPolicy`, and targeted pane Maximize/Close over `harbor-ipc` |
| T0002 | [T0002-pane-hover-pill-and-maximized-indicator-ui.md](./T0002-pane-hover-pill-and-maximized-indicator-ui.md) | Multi-pane per-pane top-center hover pill, maximized status pill, shortcut tooltips, and `tab_rail` zoomed badge |
| T0003 | [T0003-pane-drag-rearrange-and-tab-rail-detach-merge.md](./T0003-pane-drag-rearrange-and-tab-rail-detach-merge.md) | Server-authoritative within-tab swap/edge-dock drag and cross-tab detach/merge via `tab_rail` |
