# Edge-Style Tab Drag-and-Drop and Hover-to-Group

**Ticket ID:** T0004
**Source:** [Spec 0062](../../spec/0062-vertical-tab-groups.md) (`R6`), [ADR 0123](../../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)
**Status:** Todo

## Goal

Add pointer-based Edge-style drag-and-drop to the vertical `tab_rail` so users can reorder tabs, drag tabs into or out of groups, and hover one ungrouped tab over another to merge them into a new temporary group on release.

## Affected Surfaces

- `crates/harbor-app/src/tab_view.rs` (or rail drag controller): client-side drag session state, drop-target hit regions (insertion gap, group header/body drop, ungrouped drop), and dwell timer state (~350ms threshold).
- `crates/harbor-app-ui/src/tab_rail.rs`: pointer capture/move/release handling, insertion indicator line, group drop highlight, and hover-merge highlight on target ungrouped tab; dispatches atomic reorder/move/hover-create commands to `harbor-server`.
- `crates/harbor-server` / `harbor-ipc` (only if an atomic `CreateGroupFromTabs` helper action is needed beyond T0001's actions): ensure hover-merge creates the temporary (`persistent = false`) group containing both tabs cleanly without flicker.

## Approach

- Distinguish normal click activation from drag initiation using a small pointer movement threshold so clicking/selecting tabs never triggers accidental drags.
- When dragging an ungrouped tab over another ungrouped tab and dwelling within its merge zone for ~350ms, transition visual feedback from "reorder gap" to "merge-into-new-group highlight". Releasing while highlighted creates a new temporary (`persistent = false`) group containing both tabs, inferring `default_directory` from the target tab's usable local OSC 7 directory (if present; otherwise `None`) and naming it from that directory's basename or fallback `Group N`.
- Moving the pointer out of the merge zone or dwelling shorter than the threshold keeps ordinary reorder insertion semantics.
- Cancel active drag cleanly on `Escape`, pointer cancel, or window focus loss without mutating topology.

## Dependencies and Coordination

- **Blocked by:** T0003 (requires vertical group headers and tab row structure in `tab_rail.rs`).
- **Blocks:** T0005.
- **Coordination risks:** Respect `reduced_motion` when rendering drag/merge highlights, and ensure drag-hover dwell timing works deterministically in mounted UI tests (e.g., via injectable clock/deadline).

## Acceptance

- [ ] Mounted UI tests verify reordering tabs within ungrouped and grouped sections without accidental activation on normal click.
- [ ] Dragging a tab onto an existing group header/body moves it into that group; dragging a grouped tab to the ungrouped area removes it from the group.
- [ ] Dragging an ungrouped tab over another ungrouped tab below the dwell threshold reorders them; dwelling past the threshold (~350ms) displays the merge highlight and releasing creates a new temporary (`persistent = false`) group containing both tabs with inferred OSC 7 directory (when locally usable) and editable default name.
- [ ] Pressing `Escape` or losing window focus cancels an in-progress drag with zero server topology mutation.

## Out of Scope

- Cross-window tab dragging.
- Dragging entire groups to reorder groups (can be added later if desired, unless trivially unified with the same reorder model).
