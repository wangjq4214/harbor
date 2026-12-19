# Spatial Pane Focus and Keyboard/Mouse Divider Resizing

**Ticket ID:** T0002
**Source:** [Spec 0065](../../spec/0065-pane-navigation-resizing-and-broadcast-input.md) (`R2`, `R3`)
**Status:** Done

## Goal

Implement deterministic geometry-based directional pane focus (`Alt+Arrow`), keyboard ancestor-split divider resizing (`Alt+Shift+Arrow`, `±0.05` step), and mouse-drag split ratio synchronization back to `harbor-server` so all resizing paths share one authoritative `PaneNodeDto` state.

## Affected Surfaces

- `crates/harbor-server/src/workspace/topology.rs`: normalized `[0.0..1.0] × [0.0..1.0]` pane rectangle computation from `ServerTab.tree`, edge-clamped directional focus selection, nearest-ancestor-split `±0.05` ratio stepping (`0.05..=0.95`), and explicit split-ratio sync handler.
- `crates/harbor-widget/src/widgets/split_pane.rs`: expose/emit ratio commit callback or change notification when pointer drag updates `SplitController` (without triggering feedback loops on server-driven updates).
- `crates/harbor-app/src/pane_layout.rs` & `crates/harbor-app-ui/src/workspace.rs`: associate split-tree path/identity with `PaneLayout::Split` / `SplitPane` if needed for drag sync.
- `src/remote_session/commands.rs` & `src/remote_session/pane_registry.rs`: dispatch `app.focus-pane-*` and `app.resize-pane-*` over IPC, sync frontend mouse divider drag ratios to `harbor-server`, and restore focus to the active terminal without toast notices.

## Approach

- **Spatial focus:** Recursively subdivide `[0.0, 0.0, 1.0, 1.0]` across `PaneNodeDto::Split { axis, ratio, .. }` to obtain every leaf's normalized `Rect`. Filter candidates strictly on the requested side of `focused_pane` (e.g., for Right, `candidate.min_x >= current.max_x - eps` or directional center/edge ordering), score by largest perpendicular overlap first and shortest edge distance second, and no-op at outer edges (no wrap).
- **Keyboard resize:** Walk the path from root to `focused_pane` to find the deepest `Split` matching the requested axis (`Horizontal` for Left/Right, `Vertical` for Up/Down). Adjust `ratio` by `±0.05` in the requested direction (`Left`/`Up` decrease `ratio`, `Right`/`Down` increase `ratio`), clamp to `0.05..=0.95`, and emit `WorkspaceTopologyChanged` only if the ratio changed.
- **Mouse drag sync:** Only send `PaneActionDto` ratio sync on user pointer drag changes (not when `build_pane_layout` initializes `SplitController` from `WorkspaceTopologyDto`) so re-applying server snapshots never loops.

## Dependencies and Coordination

- **Blocked by:** T0001 (requires `PaneCommand`, `PaneActionDto`, and `PROTOCOL_VERSION = 9`).
- **Blocks:** T0004.
- **Coordination risks:** Shares `crates/harbor-server/src/workspace/topology.rs` and `src/remote_session/commands.rs` with T0003; keep spatial focus/resize logic isolated in helper functions and dedicated `execute_pane_action` arms.

## Acceptance

- [x] `harbor-server` unit tests cover normalized rectangle layout, asymmetric nested splits (2, 3, and 4+ panes), perpendicular-overlap preference, edge-distance tie-breaking, outer-edge clamping (no wrap), and no-op when single-pane or maximized.
- [x] `harbor-server` unit tests verify `±0.05` stepping along nearest matching-axis ancestor splits, `0.05..=0.95` clamping, no-op when no matching-axis ancestor exists, and server ratio persistence across subsequent splits/closes.
- [ ] Client-server tests verify mouse-drag ratio sync updates `ServerTab.tree` without feedback loops and survives topology updates and client reattach. (Unit-verified in `harbor-widget` & `harbor-server`; full IPC reattach E2E covered in T0004.)

## Out of Scope

- Broadcast input routing and warning chrome (T0003).
- End-to-end documentation updates (T0004).
