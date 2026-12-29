# Extensible Exclusive Application Popups

**Status:** Active
**Date:** 2026-10-22
**Applies to:** `crates/harbor-app/src/popups.rs`
**Enforced by:** `crates/harbor-app-ui/src/workspace/tests/popups.rs`
**Revisit when:** Application popups adopt a restoration stack or allow concurrent modal overlays.
**Amended in part by:** [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md) (in-window confirmation overlays participate in `PopupSlot`).
**Related:** [ADR 0064](./0064-widget-and-application-component-ownership.md), [ADR 0069](./0069-command-palette-source-aware-availability-and-focus.md), [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md).

## Context

Independently tracking search visibility, command-palette state, and future overlay popups risks overlapping modals and forces every new popup kind to edit pairwise exclusion logic across existing popups.

## Decision

- Centrally manage single-slot popup exclusivity (`PopupSlot`) across search, command palette, in-window confirmation overlays ([ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md)), and future participating popups without enumerating concrete popup kinds in a central closed list.
- Opening a participating popup performs a real close on any active popup (no waiting queue, suspended stack, or hidden-search preservation; displacing search clears its query and results) and moves focus to the new popup.
- Floating notifications ([ADR 0063](./0063-root-composable-escape-and-quiet-configuration-notices.md)) remain outside this single-slot exclusivity contract.
- *2026-12-28 clarification:* Participating popups also own their modal command-admission allowlists via `Popup::admits_command` (checked through `WorkspaceUiController::active_popup_admits`), avoiding central popup-kind enumeration in host command dispatch.

## Consequences

- Adding new popup kinds does not require updating pairwise exclusion rules in existing popups.
