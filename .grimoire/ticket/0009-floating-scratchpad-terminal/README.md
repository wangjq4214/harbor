# Floating Scratchpad Terminal

**Source:** [Issue #296](https://github.com/wangjq4214/harbor/issues/296), [Spec 0080](../../spec/0080-floating-scratchpad-terminal.md), [ADR 0137](../../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)
**Ticket folder:** `.grimoire/ticket/0009-floating-scratchpad-terminal/`

## Overview

Delivers a single window-wide, server-owned floating scratchpad terminal rendered as a `Native Glass Material` `Portal` overlay that persists across tab switches and frontend reattaches, minimizes to a bottom-right ghost-fading corner pill (reusing the `Hidden` Tab Rail visual and `2500ms` idle-fade pattern without colliding with the top-left Tab Rail trigger), forwards `Esc` and terminal input cleanly, supports drag/resize and outside-click collapse, and promotes its live PTY session into a regular tab without interrupting the running process.

## Delivery Surfaces

- `crates/harbor-ipc` — `PROTOCOL_VERSION` bump (`16` → `17`), scratchpad state in `WorkspaceTopologyDto`, and scratchpad lifecycle/promote protocol messages.
- `crates/harbor-server` — `Workspace.scratchpad` session ownership, CWD inheritance, PTY exit cleanup, promote-to-tab transfer, and exclusion from `workspace-state.json`.
- `crates/harbor-app` & `src/` — scratchpad UI state/geometry controller, `2500ms` idle-ghost timer, `AppCommand` (`app.toggle-scratchpad` default `Ctrl+Shift+J`, promote, close), focus/`Esc` routing, and client hot-reattach bridge wiring.
- `crates/harbor-app-ui` — below-`PopupSlot` `Portal` floating window (`harbor_widget::view!`), drag/resize handles, outside-click collapse, bottom-right minimized corner pill (`GlassAppearance::hidden_rail_button_for`), and UI/GPU tests.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Application controller, command availability, and host `TerminalWidgetBridge` wiring depend on the bumped `harbor-ipc` protocol (`PROTOCOL_VERSION == 17`) and `harbor-server` scratchpad lifecycle/promote endpoints. |
| T0002 | T0003 | `harbor-app-ui` `Portal` floating window, outside-click collapse, and bottom-right corner pill consume the controller state, clamped rect, idle-ghost signal, and commands defined in T0002. |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001, T0002 | Protocol handshake/serialization lockstep between `crates/harbor-ipc`, `crates/harbor-server`, and `src/remote_session` | Land `T0001` IPC DTOs and server handlers first; keep `src/` client match arms compiling via minimal stubs only if staged separately, or execute `T0001` → `T0002` sequentially. |
| T0002, T0003 | Shared `crates/harbor-app/src/workspace.rs` controller exports and `crates/harbor-app-ui/src/workspace.rs` focus/popup boundaries | Define the `WorkspaceUiController` scratchpad API surface in `T0002` before wiring `harbor-app-ui` presentation in `T0003`. |

## Recommended Order

`T0001` → `T0002` → `T0003` (linear along the real protocol → controller → UI dependencies).

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-server-ipc-scratchpad-session-lifecycle.md](./T0001-server-ipc-scratchpad-session-lifecycle.md) | `harbor-ipc` v17 contract and `harbor-server` scratchpad lifecycle, CWD inheritance, and lossless promote-to-tab |
| T0002 | [T0002-scratchpad-controller-commands-and-routing.md](./T0002-scratchpad-controller-commands-and-routing.md) | `harbor-app` scratchpad controller, `Ctrl+Shift+J` & Command Palette actions, `Esc` focus routing, and `src/` bridge wiring |
| T0003 | [T0003-floating-scratchpad-portal-ui-and-corner-pill.md](./T0003-floating-scratchpad-portal-ui-and-corner-pill.md) | `harbor-app-ui` `Native Glass Material` floating `Portal`, drag/resize, outside-click collapse, and bottom-right ghost-fading pill |
