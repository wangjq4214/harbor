# Pane Maximize UI Affordances, Auto-Restore, and Drag Rearrangement

**Spec ID:** 0078
**Status:** Draft
**Date:** 2026-12-23
**Sources:** [Issue #297](https://github.com/wangjq4214/harbor/issues/297), parent tracker #275, conversation refinement decisions, [ADR 0135](../adr/0135-pane-maximize-affordances-and-drag-rearrangement.md)

## Requirements

1. **Single-key maximize/restore toggle shortcut:**
   - Keep `app.maximize-pane` (`AppCommand::Pane(PaneCommand::Maximize)`) bound to `Ctrl+Shift+M` by default as a single-key toggle (press once to maximize, press again to restore), customizable via `[keybindings]`.
   - Display the current resolved shortcut hint in the hover pill Maximize/Restore control and maximized status pill tooltips.
2. **Per-pane top-center hover pill (multi-pane tabs only, no context menu):**
   - Display a subtle translucent indicator bar at the **top-center** of each pane **only in multi-pane tabs** (`pane_count > 1`). Single-pane tabs show no indicator bar and remain unobscured.
   - Hovering over the bar smoothly expands it into a compact liquid-glass action pill containing quick actions targeting that specific pane (even when unfocused): **Maximize / Restore** and **Close**.
   - At rest, the bar stays minimal so terminal content remains readable.
   - No right-click context menu is added.
3. **Maximized state indicator and tab-rail badge:**
   - While a pane is maximized (`TabSnapshot.maximized == true`), render a persistent lightweight liquid-glass indicator pill at the top-center (e.g., `Maximized (1/N) · Restore`) so users always know other panes are hidden and can restore with a single click in addition to the shortcut and Command Palette.
   - Display a subtle zoomed badge/icon on the corresponding tab item in `tab_rail`.
4. **Auto-restore before pane topology, navigation, and resize commands:**
   - When a pane is maximized and the user invokes `SplitHorizontal`, `SplitVertical`, `FocusLeft`, `FocusRight`, `FocusUp`, `FocusDown`, `Next`, `Previous`, `ResizeLeft`, `ResizeRight`, `ResizeUp`, or `ResizeDown`, automatically exit maximized state first and then execute the command rather than rejecting or no-oping it.
   - Update `AvailabilityPolicy` and Command Palette availability in `crates/harbor-app/src/command.rs` accordingly.
   - Preserve `Broadcast Input` safety ([ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)): `ToggleBroadcastInput` remains unavailable while maximized, and `broadcast_input` automatically clears on entering maximize or dropping to `<= 1` pane.
5. **Drag-to-rearrange via the top-center translucent indicator bar:**
   - Enabled only in multi-pane, unmaximized tabs. Pressing and dragging the indicator bar past a small movement threshold initiates pane drag (avoiding accidental drag on click).
   - Pressing `Esc` cancels an active drag without mutating workspace topology.
   - **Within-tab placement:**
     - Dragging over another pane's **center** zone swaps the two panes in-place in `ServerTab.tree`, preserving tree structure and split ratios.
     - Dragging over another pane's **top / bottom / left / right** edge zone detaches the dragged pane and splits the target pane on that side.
     - Show a translucent drop-zone preview overlay indicating the pending center swap or edge split.
     - Dropping onto the dragged pane itself or an invalid area cancels with no mutation.
   - **Cross-tab / tab-rail placement:**
     - Dropping onto the **tab rail** (empty space, between rail items, or into a tab group) detaches the pane into a **new tab** at that rail position (inheriting group membership when dropped into a group), preserves the live session/PTY without restart, and activates the new tab.
     - Dropping directly onto **another tab item** in the tab rail merges immediately on drop as a **horizontal (left/right) split** beside that target tab's focused pane (auto-restoring the target tab first if maximized), preserves the live session/PTY without restart, and switches focus to the target tab / moved pane.
     - Detaching a pane that reduces the source tab to `<= 1` pane automatically clears `broadcast_input` on the source tab.
     - All rearrange, detach, and merge mutations mark workspace state dirty for opt-in `Workspace Session Persistence` ([ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md)).
6. **UI composition, appearance, and animation invariants:**
   - Compose new UI chrome with `harbor_widget::view!` ([ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)).
   - Style pills and previews using `GlassAppearance` and appearance/accessibility tokens ([ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).
   - Drive hover expansion with `Widget Animation` honoring `Theme.reduced_motion` ([ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md)).

## Solution

- **Existing baseline reused:**
  - `app.maximize-pane` (`PaneCommand::Maximize`) is already registered in `crates/harbor-app/src/command.rs` with default chord `Ctrl+Shift+M` and toggles `ServerTab.maximized_pane` in `crates/harbor-server/src/workspace/topology.rs`.
  - `ServerTab::split_focused` already clears `maximized_pane = None`, and `PaneActionDto::Focus(pane_id)` already clears `maximized_pane` when focusing a different pane.
  - `TabSnapshot` already exposes `pane_count`, `maximized`, and `broadcast_input`.
- **Backend changes (`harbor-ipc`, `harbor-server`):**
  - Bump `harbor-ipc::PROTOCOL_VERSION` from `15` to support extended `PaneActionDto` variants: targeted maximize/close (`PaneIdDto`) and server-authoritative pane rearrangement (`Swap`, edge-dock `MoveToPane` / `Dock`, `DetachToNewTab` with optional group/index, and `MergeIntoTab` as a horizontal split beside the target tab's focused pane).
  - Update `execute_pane_action_inner` in `crates/harbor-server/src/workspace/topology.rs` so `Next`, `Previous`, `FocusDirection`, and `ResizeDirection` exit maximized state before executing rather than returning early via `active_multi_pane_unmaximized_mut`.
  - Add pure split-tree helpers in `crates/harbor-server/src/workspace/pane_tree.rs` for in-place leaf swapping and detach-plus-directional-split insertion.
  - Reuse `clear_broadcast_if_single_or_maximized`, `normalize_tab_order`, and `mark_workspace_state_dirty` on all detach/merge/rearrange mutations.
- **Application & UI changes (`harbor-app`, `harbor-app-ui`):**
  - Update `availability_policy` in `crates/harbor-app/src/command.rs` so directional focus and resize commands are available on maximized multi-pane tabs while `ToggleBroadcastInput` stays `AvailabilityPolicy::MultiPaneUnmaximized`.
  - Add a pane drag controller in `harbor-app` tracking source pane identity, threshold activation, active drop target (within-tab pane zone vs. tab-rail slot/group/tab), and `Esc` cancellation.
  - Render per-pane top-center hover pills (multi-pane only), maximized status pill, tab-rail zoomed badge, within-tab drop-zone preview overlay, and tab-rail drop highlight in `crates/harbor-app-ui`.
  - Wire tooltip text from the active `ResolvedKeybindings` for `app.maximize-pane`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Hover pill & drag actions | `harbor-app-ui` ↔ `harbor-app` | Per-pane `PaneBinding`, resolved shortcut for `app.maximize-pane`, pane drag controller state, and `Esc` cancel action | Targeted maximize/close commands, hover-expanded pill state, and validated drag-end dispatch |
| Pane action wire contract | `harbor-app` ↔ `harbor-ipc` ↔ `harbor-server` | Bumped `PROTOCOL_VERSION` (from `15`), extended `PaneActionDto` carrying explicit `PaneIdDto` targets and rearrange/detach/merge payloads | Authoritative server mutation and updated `WorkspaceTopologyChanged` snapshot without PTY restart |
| Topology safety & persistence | `harbor-server` topology ↔ `Broadcast Input` / `Tab Group` / `Workspace Session Persistence` | Existing `clear_broadcast_if_single_or_maximized`, `normalize_tab_order`, and `mark_workspace_state_dirty` hooks | No stale broadcast on single-pane/maximized tabs, normalized rail/group order, and dirty-marked persistence state |

## End-to-End Tests

### Per-pane hover pill expand, targeted actions, and single-pane unobscured invariant
- **Given:** A single-pane tab and a multi-pane tab with pane A focused and pane B unfocused.
- **When:** Viewing the single-pane tab, then switching to the multi-pane tab, hovering pane B's top-center translucent bar, and clicking **Maximize** (and later **Close** on an unfocused pane).
- **Then:** The single-pane tab renders no top-center bar; hovering pane B's bar smoothly expands into the liquid-glass action pill with resolved `Ctrl+Shift+M` hint (or overridden keybinding); clicking **Maximize** maximizes pane B (not pane A), and clicking **Close** closes the targeted pane.

### Maximized status pill, single-key toggle, and tab-rail zoomed indicator
- **Given:** A multi-pane tab (`N >= 2`) with pane A focused.
- **When:** Pressing `Ctrl+Shift+M`, observing the UI, and then restoring via the status pill click (or pressing `Ctrl+Shift+M` again).
- **Then:** While maximized, a persistent lightweight liquid-glass pill (`Maximized (1/N) · Restore`) appears at top-center with shortcut tooltip and the tab item in `tab_rail` shows a subtle zoomed badge; restoring returns all panes to their prior split tree and clears the pill and badge.

### Auto-restore on pane commands with `Broadcast Input` safety preserved
- **Given:** A multi-pane tab with a pane maximized (`broadcast_input == false`).
- **When:** Invoking `SplitHorizontal`, `SplitVertical`, `FocusLeft/Right/Up/Down`, `Next`, `Previous`, or `ResizeLeft/Right/Up/Down` via shortcut or Command Palette; also checking `ToggleBroadcastInput` availability while maximized and entering maximize while broadcast is enabled.
- **Then:** Navigation, split, and resize commands are available in the Command Palette, exit maximized state first, and execute their action; `ToggleBroadcastInput` stays disabled while maximized, and entering maximize clears `broadcast_input`.

### Within-tab drag: center swap, edge dock split, and `Esc` cancel
- **Given:** An unmaximized multi-pane tab with at least two panes and non-default split ratios.
- **When:** Pressing and dragging pane A's top-center indicator bar past the movement threshold over pane B's center (releasing), then dragging over pane B's edge (releasing), and repeating with `Esc` before release (and dropping on self).
- **Then:** Center drop swaps panes A and B in-place while preserving tree structure and split ratios; edge drop detaches A and splits B on the previewed side; translucent drop-zone preview matches the active zone; `Esc` and self-drop cancel with no topology change.

### Cross-tab drag to tab rail: detach to new tab and direct merge onto another tab
- **Given:** A multi-pane tab (source, with `broadcast_input == true` and 2 panes) and another tab (target, maximized, with a live shell).
- **When:** Dragging one pane's indicator bar to an empty/between/group slot on `tab_rail` and releasing; and in another run, dropping directly onto the target tab item.
- **Then:** Dropping onto a rail slot/group creates and activates a new tab at that position (inheriting group membership if inside a group) with the same live session/PTY; dropping onto the target tab auto-restores the target tab, merges the moved pane as a horizontal (left/right) split beside the target tab's focused pane, focuses it with the same live session/PTY, clears `broadcast_input` on the 1-pane source tab, and marks workspace state dirty.

## Decisions

- **Choice:** Keep `Ctrl+Shift+M` as the default single-key toggle for `app.maximize-pane` and display the resolved chord in tooltips.
  - **Reason/source:** Confirmed in conversation refinement; matches existing registry binding in `crates/harbor-app/src/command.rs`.
- **Choice:** Show the top-center translucent indicator bar / drag handle only in multi-pane tabs (`pane_count > 1`), with no right-click context menu.
  - **Reason/source:** Issue #297 agreed design and conversation refinement (keep single-pane terminals unobscured).
- **Choice:** Direct drop onto another tab item in `tab_rail` merges immediately as a horizontal split beside that tab's focused pane (auto-restoring the target if maximized).
  - **Reason/source:** Confirmed in conversation refinement.
- **Choice:** Execute all pane rearrange, detach, and merge mutations authoritatively in `harbor-server` over `harbor-ipc`, preserving live PTYs, `Broadcast Input` safety, and dirty-marked persistence.
  - **Reason/source:** [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md), [ADR 0135](../adr/0135-pane-maximize-affordances-and-drag-rearrangement.md).

## Test Plan

- **Unit tests:**
  - `crates/harbor-app/src/command.rs` — `AvailabilityPolicy` and Command Palette availability for maximized multi-pane tabs (navigation/split/resize enabled, `ToggleBroadcastInput` still disabled).
  - `crates/harbor-server` — `pane_tree.rs` swap and edge-dock split geometry; `topology.rs` auto-restore on all listed pane commands, targeted maximize/close on unfocused panes, detach-to-new-tab (ungrouped and into group), merge-into-tab (auto-restore maximized target, horizontal split beside focused pane), broadcast clearing when source drops to 1 pane, live session ID preservation, and workspace state dirty marking.
  - `crates/harbor-app` — pane drag controller threshold activation, zone hit-testing, and `Esc` cancel.
  - `crates/harbor-app-ui` — single-pane unobscured invariant, hover pill expansion & targeted clicks, resolved shortcut tooltip, maximized pill & tab-rail zoomed badge, drop-zone preview rendering, and `Broadcast Input` co-existence.
- **GPU / render tests:** `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1` for liquid-glass pills, tab-rail zoomed badge, and drop-zone previews.
- **Local fast gate:** `pwsh -NoProfile -File scripts/dev/check_quick.ps1`.

## Out of Scope

- Right-click pane context menu.
- Top-center indicator bar or drag handle on single-pane tabs.
- Spring-loaded hover-dwell tab switching during pane drag.
- Cross-window pane dragging.
