# Vertical Tab Rail Group Headers, Compact Mode, and Context Menu

**Ticket ID:** T0003
**Source:** [Spec 0062](../../spec/0062-vertical-tab-groups.md) (`R1`, `R2`, `R5`, `R7`), [ADR 0077](../../adr/0077-extensible-exclusive-application-popups.md), [ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md)
**Status:** Done

## Goal

Render collapsible vertical Tab Groups and ungrouped tabs in `tab_rail` using `harbor_widget::view!`, support `Compact` rail mode, and provide a `PopupSlot`-exclusive right-click group context menu and create/edit overlay plus Command Palette group commands.

## Affected Surfaces

- `crates/harbor-app/src/popups.rs`, `command.rs`, `tab_view.rs`, `workspace/palette.rs`: `PopupSlot` models for group right-click context menu and group create/edit dialog, `AppCommand` catalog entries (create group, rename/edit directory, toggle persistence, collapse/expand, delete/ungroup), and `TabUiController` focus handles.
- `crates/harbor-app-ui/src/tab_rail.rs`, `workspace.rs` (and new context menu / group editor UI views): `view!`-composed group headers (collapse toggle, title, subtle directory indicator/tooltip, group `+` button, grouped tab indentation, unread/status roll-up when collapsed), `Compact` mode presentation, and right-click context menu actions:
  - New tab in group
  - Rename / Edit default directory
  - Toggle persistence (`persistent`)
  - Collapse / Expand
  - Delete / Ungroup

## Approach

- Follow [ADR 0116](../../adr/0116-prefer-view-macro-for-application-ui-composition.md) (`harbor_widget::view!`) for group headers, context menu, and editor overlays, using `ProductTokens` / `ResolvedAppearance` so light, dark, and high-contrast themes remain consistent.
- Register the group context menu and create/edit overlay through `PopupSlot` ([ADR 0077](../../adr/0077-extensible-exclusive-application-popups.md)) so opening a group menu dismisses any active palette/confirmation/search popup cleanly, prevents PTY keyboard leakage, and closes on `Escape` or outside click.
- Ensure `Compact` mode (`RailPresentation::Compact`) keeps group headers and grouped tabs within the narrow rail width without clipping errors or broken hit-testing, and keyboard navigation (`Ctrl+1..9`, next/previous tab) remains predictable.

## Dependencies and Coordination

- **Blocked by:** T0001 (requires IPC DTOs, `TabUiState` group structure, and server mutation commands).
- **Blocks:** T0004, T0005.
- **Coordination risks:** Shares `crates/harbor-app-ui/src/tab_rail.rs` with T0004; complete structural group/tab row rendering here before T0004 adds drag-and-drop overlays.

## Acceptance

- [ ] Mounted `harbor-app-ui` tests verify rendering expanded/collapsed groups alongside ungrouped tabs, clicking `+` to launch in group, and `Compact` mode layout bounds.
- [ ] Right-clicking a group header opens the context menu inside `PopupSlot`, dismissing any competing popup, and supports New tab in group, Rename/Edit default directory, Toggle persistence, Collapse/Expand, and Delete/Ungroup.
- [ ] `Escape` and outside click dismiss the group context menu / edit overlay without leaking keystrokes to the active terminal PTY.
- [ ] Command Palette exposes group actions respecting source-aware availability and focus rules ([ADR 0069](../../adr/0069-command-palette-source-aware-availability-and-focus.md)).

## Out of Scope

- Pointer drag-and-drop reordering and hover-to-group (T0004).
- Server-side disk serialization of `persistent` groups (T0002).
