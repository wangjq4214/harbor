# Spatial Pane Navigation, Keyboard Divider Resizing, and Broadcast Input

**Source:** [Spec 0065](../../spec/0065-pane-navigation-resizing-and-broadcast-input.md), [GitHub Issue #267](https://github.com/wangjq4214/harbor/issues/267)
**Ticket folder:** `.grimoire/ticket/0004-pane-navigation-resizing-and-broadcast-input/`

## Overview

Upgrade Harbor's split-pane ergonomics end to end on top of the server-authoritative pane workspace ([Spec 0056](../../spec/0056-pane-workspace.md), [ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md)):

- Register nine palette-visible `PaneCommand` entries (`app.focus-pane-{left,right,up,down}` on `Alt+Arrow`, `app.resize-pane-{left,right,up,down}` on `Alt+Shift+Arrow`, and `app.toggle-broadcast-input` unbound by default) participating in `[keybindings.*]` overrides ([ADR 0040](../../adr/0040-application-command-dispatch-and-keybinding-precedence.md)) and Command Palette availability ([ADR 0069](../../adr/0069-command-palette-source-aware-availability-and-focus.md)).
- Implement deterministic normalized-geometry spatial pane focus (edge-clamped, overlap-first tie-breaking), `±0.05` ancestor-split divider resizing, and client-to-server mouse-drag ratio synchronization.
- Implement opt-in per-tab broadcast input routing (keyboard, IME commit, and confirmed paste) with automatic shutoff on single-pane transition or maximize, plus unmistakable `view!`-composed warning chrome (`BROADCAST` badge + high-contrast pane borders + tab-rail indicator) per [ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md) and [ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md).
- Deliver full E2E, WARP GPU, and bilingual user documentation ([ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md)).

## Delivery Surfaces

- Commands & Application State: `crates/harbor-app/src/command.rs`, `tab_view.rs`, `workspace/palette.rs`, `pane_layout.rs`
- IPC Protocol & Codec: `crates/harbor-ipc/src/lib.rs`, `protocol.rs`, `codec.rs`
- Server Topology & Input Routing: `crates/harbor-server/src/workspace.rs`, `workspace/topology.rs`, `workspace/commands.rs`, `runtime.rs`
- Client Remote Session & Split Widget: `src/remote_session/`, `crates/harbor-widget/src/widgets/split_pane.rs`
- Broadcast Warning Chrome: `crates/harbor-app-ui/src/workspace.rs`, `tab_rail.rs`, `appearance/`
- Verification & Bilingual Docs: `tests/client_server_e2e.rs`, `crates/harbor-app-ui/tests/`, `docs/app/{panes,commands}.md`, `docs/zh-CN/app/{panes,commands}.md`

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Spatial focus, keyboard divider resize, and mouse-drag ratio sync require the `PaneCommand` variants, `PaneActionDto` extensions, and `PROTOCOL_VERSION = 9` codec from T0001. |
| T0001 | T0003 | Broadcast input routing and warning chrome require `app.toggle-broadcast-input`, `PaneActionDto::ToggleBroadcastInput`, and `TabSummaryDto::broadcast_input` from T0001. |
| T0002, T0003 | T0004 | Full client-server E2E, WARP UI verification, and bilingual documentation require both navigation/resizing and broadcast routing/chrome to be implemented. |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0002, T0003 | Both edit `crates/harbor-server/src/workspace/topology.rs` and `src/remote_session/commands.rs` | T0002 owns `ServerTab.tree` geometry/ratio helpers (`FocusDirection`, `ResizeDirection`, `SetSplitRatio`); T0003 owns `ServerTab.broadcast_input` and `commands.rs` input fan-out; keep `execute_pane_action` match arms cleanly separated. |
| T0002, T0003 | Both touch `crates/harbor-app-ui/src/workspace.rs` | T0002 only passes split identity/drag callback if needed in `build_pane_layout`; T0003 wraps pane leaves/panels with broadcast warning border and badge. |

## Recommended Order

1. Start with **T0001** (command registry, `PaneCommand` / `PaneActionDto` / `TabSummaryDto`, and `PROTOCOL_VERSION = 9` codec).
2. Next run **T0002** (spatial pane focus, keyboard divider resize, and mouse-drag ratio sync) and **T0003** (per-tab broadcast input routing, safety shutoffs, and visual warning chrome) in parallel with coordination on `topology.rs`.
3. Finish with **T0004** (full client-server E2E, `dx12-warp` GPU verification, bilingual user docs, and workspace quality gates).

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-pane-commands-and-ipc-protocol.md](./T0001-pane-commands-and-ipc-protocol.md) | Nine `PaneCommand` descriptors, default chords, and `PROTOCOL_VERSION = 9` IPC contract |
| T0002 | [T0002-spatial-pane-focus-and-divider-resizing.md](./T0002-spatial-pane-focus-and-divider-resizing.md) | Normalized-geometry directional focus, `±0.05` keyboard resize, and mouse ratio sync |
| T0003 | [T0003-broadcast-input-routing-and-visual-warning.md](./T0003-broadcast-input-routing-and-visual-warning.md) | Per-tab broadcast routing, single-pane/maximize shutoffs, and warning border/badge UI |
| T0004 | [T0004-verification-and-bilingual-docs.md](./T0004-verification-and-bilingual-docs.md) | Client-server E2E, WARP UI verification, bilingual user docs, and quality gates |
