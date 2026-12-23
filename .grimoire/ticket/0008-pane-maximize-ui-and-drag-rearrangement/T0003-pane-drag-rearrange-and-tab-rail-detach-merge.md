# Pane Drag-to-Rearrange and Tab-Rail Detach/Merge

**Ticket ID:** T0003
**Source:** [Issue #297](https://github.com/wangjq4214/harbor/issues/297), [Spec 0078](../../spec/0078-pane-maximize-ui-and-drag-rearrangement.md), [ADR 0135](../../adr/0135-pane-maximize-affordances-and-drag-rearrangement.md)
**Status:** Todo

## Goal

Allow users in multi-pane, unmaximized tabs to press and drag a pane's top-center translucent indicator bar to rearrange panes within the tab (center swap preserving split ratios, or top/bottom/left/right edge dock split with translucent preview) or across tabs via `tab_rail` (detach into a new tab at the dropped rail position/group, or drop directly onto another tab to merge horizontally beside its focused pane) while preserving live sessions/PTYs, `Broadcast Input` safety, and `Workspace Session Persistence`.

## Affected Surfaces

- `crates/harbor-ipc/src/lib.rs` and `crates/harbor-ipc/src/protocol.rs` — add `PaneActionDto` variants for within-tab center swap, within-tab edge-dock split, detach-to-new-tab (optional group/index), and merge-into-tab (target `TabIdDto`); bump `PROTOCOL_VERSION` if separate from T0001.
- `crates/harbor-server/src/workspace/pane_tree.rs` — pure split-tree helpers for in-place leaf swap (preserving tree structure and ratios) and detach-plus-directional-split insertion.
- `crates/harbor-server/src/workspace/topology.rs` — authoritative handlers for swap, edge dock, detach-to-new-tab (reusing `normalize_tab_order` and group membership rules), and merge-into-tab (auto-restoring a maximized target tab before horizontal splitting beside its focused pane); preserve live `SessionIdDto`/PTY, call `clear_broadcast_if_single_or_maximized` on the source tab, and call `mark_workspace_state_dirty`.
- `crates/harbor-app` — pane drag controller tracking source pane, movement threshold activation, active drop target (within-tab pane zone vs. tab-rail slot/group/tab), and `Esc` cancellation.
- `crates/harbor-app-ui/src/workspace.rs` and `crates/harbor-app-ui/src/tab_rail.rs` — attach pointer press/move/release drag gesture to the multi-pane top-center indicator bar (disabled in single-pane and maximized tabs), render translucent within-tab drop-zone preview overlays and tab-rail drop highlights, and bind `Esc` cancellation.

## Approach

- Follow the existing `TabDragController` / `CancelTabDragAction` pattern in `crates/harbor-app/src/tab_drag.rs` and `crates/harbor-app-ui/src/workspace.rs` for drag threshold, visual state signal, and `Esc` cancellation.
- Keep pointer drag hit-testing deterministic from current pane allocations and `tab_rail` rects:
  - Within-tab pane hit-testing partitions each target pane rect into center (swap) vs. top/bottom/left/right edge zones (dock split); self-drop and invalid areas cancel cleanly.
  - Dropping on empty rail space, between rail items, or inside a tab group detaches into a new tab at that position (inheriting group membership when dropped into a group) and activates it.
  - Dropping directly on another tab item merges immediately as a horizontal (left/right) split beside that target tab's focused pane (auto-restoring if maximized) and switches focus to the moved pane.
- Ensure all server mutations preserve live `ServerPane` / `SessionIdDto` entries without restarting PTYs, call `clear_broadcast_if_single_or_maximized` when the source tab drops to `<= 1` pane, and mark workspace state dirty for ADR 0132 persistence.

## Dependencies and Coordination

- **Blocked by:** T0002 (attaches drag gesture to the multi-pane top-center indicator bar built in T0002).
- **Blocks:** none.
- **Coordination risks:** Shares `PaneActionDto` / `PROTOCOL_VERSION`, `topology.rs`, `workspace.rs`, and `tab_rail.rs` with T0001/T0002; coordinate protocol versioning if landing together.

## Acceptance

- [ ] Dragging is enabled only in multi-pane, unmaximized tabs; press without exceeding the movement threshold does not start a drag, and `Esc` cancels any active drag with no mutation.
- [ ] Within-tab center drop swaps the two panes in-place preserving tree structure and split ratios; edge drop detaches the dragged pane and splits the target pane on the previewed side; self-drop/invalid drop performs no mutation.
- [ ] A translucent drop-zone preview overlay accurately reflects the active within-tab center/edge drop target, and `tab_rail` highlights valid rail/group/tab drop targets.
- [ ] Dropping onto `tab_rail` (empty space, between items, or into a group) detaches the pane into a new tab at that position (inheriting group membership when inside a group) and activates it with the same live session/PTY.
- [ ] Dropping directly onto another tab item merges immediately as a horizontal split beside that target tab's focused pane (auto-restoring the target tab first if maximized) and focuses it with the same live session/PTY.
- [ ] Detaching a pane that reduces the source tab to `<= 1` pane automatically clears `broadcast_input` on the source tab, and all rearrange/detach/merge mutations mark workspace state dirty.
- [ ] Unit tests (`harbor-server`, `harbor-app`, `harbor-app-ui`), offscreen GPU tests (`dx12-warp`), and `scripts/dev/check_quick.ps1` pass.

## Out of Scope

- Dragging a pane out of a single-pane tab.
- Spring-loaded hover-dwell tab switching during pane drag.
- Cross-window pane dragging.
- Right-click pane context menu.
