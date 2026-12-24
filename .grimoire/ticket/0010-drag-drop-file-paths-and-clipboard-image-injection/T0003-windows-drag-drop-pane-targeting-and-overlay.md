# Windows Drag-and-Drop Pane Targeting and Hover Overlay

**Ticket ID:** T0003
**Source:** [Spec 0081](../../spec/0081-drag-drop-file-paths-and-clipboard-image-injection.md), [ADR 0138](../../adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md), [ADR 0124](../../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), GitHub Issue [#265](https://github.com/wangjq4214/harbor/issues/265)
**Status:** Done

## Goal

Wire `WindowEvent::HoveredFile`, `WindowEvent::HoveredFileCancelled`, and `WindowEvent::DroppedFile` on Windows with same-pump multi-file coalescing, Win32 cursor hit-testing against active-tab `pane_rects`, modal/chrome suppression, and a subtle pane drop-target highlight overlay honoring `Application Appearance Mode` and `reduced_motion`.

## Affected Surfaces

- `src/shell.rs` — forward `HoveredFile`, `HoveredFileCancelled`, and `DroppedFile` to `remote_session` and flush coalesced drops in `about_to_wait` (and before non-drop events).
- `src/remote_session.rs` / dedicated drop helper module — track pending drop batch, hit-test Windows cursor via `GetCursorPos` + `ScreenToClient` converted to logical dp against active-tab `pane_rects`, guard against open modal overlays (`Confirmation Input Gate`, `Command Palette`, `Quick Save`, `Resume Overlay`), and emit `ClientMessage::DropPaths`.
- `crates/harbor-app/src/pane_drag.rs` (or `workspace` UI controller) — expose `hovered_drop_pane: Signal<Option<PaneId>>` (and pane hit-test helper reusing `pane_rects`).
- `crates/harbor-app-ui/src/workspace.rs` — render the subtle drop-target highlight overlay over the hovered pane using `harbor_widget::view!`, respecting `Application Appearance Mode` and `reduced_motion`.
- Focused unit/UI tests for coalescing, modal/chrome suppression, and overlay clearing semantics.

## Approach

- On Windows, `winit 0.30` emits one coordinate-less `WindowEvent::DroppedFile` per file. Buffer dropped paths during the current event pump and flush them as a single `ClientMessage::DropPaths { pane_id, paths }` in `about_to_wait` (or before handling a subsequent non-drop event).
- Resolve the target pane at hover/drop time using Win32 `GetCursorPos` + `ScreenToClient` on the main window HWND, scaled to logical dp and matched against active-tab `pane_rects`.
- Suppress hover highlight and drop delivery when any modal overlay is open (`Confirmation Input Gate`, `Command Palette`, `Quick Save`, `Resume Overlay`) or when the cursor is outside active panes (e.g., over `tab_rail` or window chrome).
- Clear the hover highlight on `HoveredFileCancelled`, `DroppedFile`, `Focused(false)`, or tab/topology change.

## Dependencies and Coordination

- **Blocked by:** `T0002` (requires `ClientMessage::DropPaths`).
- **Blocks:** `T0005` (verification, docs, and interactive Windows QA).
- **Coordination risks:** Shares `src/remote_session/` with `T0004`; keep `T0003` scoped to drop events, cursor hit-testing, and hover state rather than `handle_paste_command` or config sync.

## Acceptance

- [x] Dragging one or more local files over an active pane displays a subtle drop-target highlight overlay honoring `Application Appearance Mode` and `reduced_motion`.
- [x] Highlight clears cleanly on `HoveredFileCancelled`, `DroppedFile`, `Focused(false)`, and tab/topology changes.
- [x] Same-pump multi-file `DroppedFile` events coalesce into one `ClientMessage::DropPaths` message targeting the pane under the cursor.
- [x] Drops are ignored when any modal overlay is open or when the cursor is outside active panes (`tab_rail` / chrome).
- [x] Unit/UI tests cover batching, hit-test suppression, and highlight overlay state transitions.

## Out of Scope

- Clipboard image paste fallback (`T0004`).
- Server-side shell path escaping and `Broadcast Input` routing (`T0002`).
- Modifying `harbor-widget::winit` unless strictly needed to expose `DroppedFile` events cleanly.
