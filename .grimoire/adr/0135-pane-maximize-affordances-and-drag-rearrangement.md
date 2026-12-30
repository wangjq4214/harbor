# Pane Maximize Affordances and Server-Authoritative Drag Rearrangement

**Status:** Active
**Date:** 2026-12-23
**Applies to:** `crates/harbor-server/src/workspace/pane_tree.rs`, `crates/harbor-server/src/workspace/panes.rs`, `crates/harbor-app-ui/src/workspace/pane_overlays.rs`
**Enforced by:** `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-app-ui/tests/pane_layout.rs`
**Revisit when:** Single-pane tabs gain top-center chrome or pane drag rearrangement stops being server-authoritative.
**Extends:** [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0116](./0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0121](./0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0124](./0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0130](./0130-widget-runtime-driven-animation-api.md), [ADR 0132](./0132-opt-in-workspace-layout-and-session-restoration.md)
**Note (2026-12-30):** Pane maximize and drag-rearrangement actions moved from `workspace/topology.rs` into `crates/harbor-server/src/workspace/panes.rs` with unchanged server-authoritative behavior.

## Context

Harbor's pane split trees and maximized state live authoritatively in `harbor-server` (`ServerTab.tree`, `ServerTab.maximized_pane`) and synchronize over `harbor-ipc` ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)). While `PaneCommand::Maximize` (`app.maximize-pane`, default `Ctrl+Shift+M`) already exists as a single-key toggle, three gaps prevent pane maximization and rearrangement from behaving cleanly within Harbor's architecture:

1. **No mouse-friendly maximize affordance or state visibility:** `crates/harbor-app-ui` renders no per-pane maximize/close trigger and no persistent indicator while a pane is maximized, unlike `Broadcast Input` ([ADR 0124](./0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)).
2. **Maximized state blocks or ignores pane commands:** `AvailabilityPolicy::MultiPaneUnmaximized` disables directional focus/resize commands in `crates/harbor-app/src/command.rs`, and `active_multi_pane_unmaximized_mut` in `crates/harbor-server/src/workspace/topology.rs` turns `Next`, `Previous`, `FocusDirection`, and `ResizeDirection` into no-ops instead of restoring the layout first.
3. **No server-authoritative pane rearrangement or cross-tab transfer:** Neither `pane_tree.rs` nor `PaneActionDto` supports swapping panes, re-docking a pane to another pane's edge, detaching a pane into a new tab (or tab group), or merging a pane into another tab while preserving the live terminal session and PTY.

## Decision

- **Server-authoritative pane rearrangement over `harbor-ipc`:**
  - All within-tab rearrangements (center swap preserving tree structure and split ratios; edge dock detaching the dragged pane and splitting the target pane on that side) and cross-tab transfers (detaching a pane into a new tab at a tab-rail position/group, or merging directly onto another tab as a horizontal split beside that tab's focused pane) execute authoritatively in `harbor-server` over extended `PaneActionDto` messages (requiring a `harbor-ipc::PROTOCOL_VERSION` bump from `15`).
  - Cross-tab detach and merge move the existing `ServerPane` and its live `SessionIdDto` without restarting the PTY or terminal session.
  - Merging onto a maximized target tab auto-restores that target tab before splitting.
  - Detaching a pane that reduces the source tab to `<= 1` pane clears `broadcast_input` on the source tab (`clear_broadcast_if_single_or_maximized`, preserving [ADR 0124](./0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)).
  - Rearrange, detach, and merge mutations invoke `mark_workspace_state_dirty` so opt-in `Workspace Session Persistence` ([ADR 0132](./0132-opt-in-workspace-layout-and-session-restoration.md)) captures the new topology, and tab-rail ordering stays normalized with `Tab Group` membership ([ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md)).
- **Auto-restore on pane topology, navigation, and resize commands (preserving `Broadcast Input` gating):**
  - Invoking `SplitHorizontal`, `SplitVertical`, `FocusLeft/Right/Up/Down`, `Next`, `Previous`, or `ResizeLeft/Right/Up/Down` while a tab is maximized exits maximized state first and then executes the command.
  - `AvailabilityPolicy` and Command Palette availability allow those commands on maximized multi-pane tabs; `ToggleBroadcastInput` remains gated to unmaximized multi-pane tabs and clears automatically on maximize or single-pane transitions per [ADR 0124](./0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md).
- **Multi-pane-only top-center liquid-glass hover pill, maximized indicator, and tab-rail zoomed badge:**
  - Single-pane tabs remain visually unobscured with no top-center bar or drag handle.
  - Multi-pane tabs render a subtle translucent indicator bar at the top-center of each pane that serves both as a hover target (smoothly expanding into a compact liquid-glass action pill with pane-targeted **Maximize / Restore** and **Close**, no right-click context menu) and as the drag handle when unmaximized.
  - Maximized tabs render a persistent lightweight liquid-glass indicator pill at top-center (with one-click restore and current resolved shortcut tooltip) and a subtle zoomed badge/icon on the corresponding `tab_rail` item.
  - All new UI chrome uses `view!` ([ADR 0116](./0116-prefer-view-macro-for-application-ui-composition.md)), `GlassAppearance` with appearance/accessibility fallbacks ([ADR 0121](./0121-application-appearance-presets-and-accessibility-fallbacks.md)), and runtime-driven animation honoring `Theme.reduced_motion` ([ADR 0130](./0130-widget-runtime-driven-animation-api.md)).

## Consequences

- Pane maximize/restore (`Ctrl+Shift+M` default toggle and mouse affordances), directional navigation, splitting, and drag rearrangement stay consistent across topology broadcasts and client detach/reattach.
- Live shells and PTYs survive cross-tab detach and merge without restart or state loss.
- Extending `PaneActionDto` requires bumping `harbor-ipc::PROTOCOL_VERSION` from `15` and updating both `harbor-server` and `harbor` together.
- Keeping the indicator bar exclusive to multi-pane tabs avoids chrome noise in single-pane terminals; dragging a lone pane out of a single-pane tab is intentionally excluded.
