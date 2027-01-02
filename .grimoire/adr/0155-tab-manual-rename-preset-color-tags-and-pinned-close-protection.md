# Tab Manual Rename, Preset Color Tags, and Pinned Close Protection

**Status:** Active
**Date:** 2027-01-01
**Applies to:** `crates/harbor-ipc/src/lib.rs`, `crates/harbor-ipc/src/protocol/topology.rs`, `crates/harbor-ipc/src/protocol/session.rs`, `crates/harbor-ipc/src/protocol/control.rs`, `crates/harbor-server/src/workspace.rs`, `crates/harbor-server/src/workspace/tabs.rs`, `crates/harbor-server/src/workspace/panes.rs`, `crates/harbor-server/src/workspace/topology_state.rs`, `crates/harbor-server/src/workspace/control.rs`, `crates/harbor-server/src/workspace_state.rs`, `crates/harbor-server/src/workspace/restore.rs`, `crates/harbor-app/src/tab_model.rs`, `crates/harbor-app/src/workspace/tab_popups.rs`, `crates/harbor-app/src/overlay/confirmation.rs`, `crates/harbor-app-ui/src/tab_popup.rs`, `crates/harbor-app-ui/src/tab_rail/items.rs`, `src/cli.rs`, `src/ctl.rs`, `src/remote_session/commands.rs`
**Enforced by:** `crates/harbor-ipc/src/protocol/tests.rs`, `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-server/src/workspace_state.rs`, `crates/harbor-app/src/command/tests.rs`, `crates/harbor-app/src/workspace/tab_popups.rs`, `crates/harbor-app/src/overlay/confirmation.rs`, `crates/harbor-app-ui/src/tab_rail/items.rs`, `tests/ctl_e2e.rs`
**Revisit when:** Arbitrary hex color tags or user-configured tag palettes in `config.toml`, silent hard-blocking close protection, or `Floating Scratchpad Terminal` renaming/tagging/pinning is required.
**Extends:** [ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md), [ADR 0064](./0064-widget-and-application-component-ownership.md), [ADR 0077](./0077-extensible-exclusive-application-popups.md), [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0116](./0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0132](./0132-opt-in-workspace-layout-and-session-restoration.md).

## Context

Users working across multiple concurrent tabs need lightweight organization (stable manual names, visual color tags) and protection against accidentally closing critical sessions. Before this change, `ServerTab` carried no custom metadata, displayed only the focused pane's dynamic `session.title`, offered no per-tab context menu or rename dialog, and closed immediately on any close command or rail button click.

Alternatives considered:

- **Silent hard-blocking close protection:** Rejected because users still expect close actions on pinned tabs to provide an explicit in-window escape hatch instead of failing silently or requiring a separate unpin step first.
- **Arbitrary custom hex color tags:** Rejected because raw user hex values complicate contrast across `Dark`, `Light`, and `HighContrast` chrome modes and blur the boundary between chrome tokens and terminal color themes ([ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md)).
- **Global cross-group pin-to-top zone:** Rejected because pulling a grouped tab out of its `TabGroup` ([ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md)) breaks group membership and directory-inheritance semantics.

## Decision

- **Server-authoritative tab metadata and IPC v34:**
  - Store `custom_title: Option<String>`, `color_tag: Option<TabColorTagDto>`, and `pinned: bool` on `ServerTab` ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)).
  - Normalize manual titles via `normalize_tab_title` (strip control characters, trim whitespace, map empty/whitespace-only values to `None`, cap at 120 Unicode scalar values). While `custom_title` is set it overrides dynamic `OSC 0`/`OSC 2` titles in summaries, the rail, and tooltips while `harbor-server` continues tracking underlying `session.title`, so clearing immediately restores the live dynamic title.
  - Bump `harbor-ipc` `PROTOCOL_VERSION` from `33` to `34`, adding `TabColorTagDto` (`Red`, `Orange`, `Yellow`, `Green`, `Cyan`, `Blue`, `Purple`), metadata fields on `TabSummaryDto`, and `ForceClose`, `SetTitle`, `SetColorTag`, and `SetPinned` on `TabActionDto`.
- **Container-scoped pin-to-top invariant:**
  - `WorkspaceTopology::normalize_tab_order` stably partitions pinned tabs into a contiguous top zone above unpinned tabs **within each container** (ungrouped top-level rail and each `TabGroup` independently).
  - `set_tab_pinned` places newly pinned tabs at the end of the container's pinned zone and newly unpinned tabs at the start of the container's unpinned zone; drag reordering and cross-group moves keep both zones contiguous.
- **Confirm-before-close guard with explicit bypasses:**
  - Unconfirmed user close requests targeting a pinned tab (`TabActionDto::Close`, `TabActionDto::CloseActive`, and `PaneActionDto::Close`/`ClosePane` when the tab has `<= 1` pane) are refused by `harbor-server` and routed on the client through `ConfirmationKind::ClosePinnedTab` in the existing `In-Window Confirmation Overlay` (`PopupSlot`, `FocusScope::modal(true)`, [ADR 0077](./0077-extensible-exclusive-application-popups.md), [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md)).
  - Confirming dispatches `TabActionDto::ForceClose(tab_id)`. Closing a non-last pane inside a multi-pane pinned tab and natural child-process exits (`exit` / PTY EOF via `remove_session_pane`) bypass confirmation.
- **Preset color tags, `PopupSlot` UI, and unbound commands:**
  - Resolve the 7 preset color tags through `ProductTokens::tab_color_tag` across `Dark`, `Light`, and `HighContrast` chrome modes, strictly independent of terminal palettes ([ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md)).
  - Compose `TabContextMenu` (rename, clear name, 7-swatch color picker + clear, pin/unpin, close) and `TabRename` modal in `harbor-app-ui` with `view!` ([ADR 0064](./0064-widget-and-application-component-ownership.md), [ADR 0116](./0116-prefer-view-macro-for-application-ui-composition.md)), rendering `Expanded` accent bars + `PIN` badges, `Compact` corner dots preserving `20x20dp` icon geometry, and `[Pinned]` tooltips.
  - Register 11 unbound palette-visible commands (`tab.rename`, `tab.clear-name`, `tab.toggle-pin`, `tab.clear-color`, `tab.set-color.{red..purple}`), gating `tab.clear-name` and `tab.clear-color` via `AvailabilityPolicy::ActiveTabHasCustomTitle` / `ActiveTabHasColorTag` ([ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md)).
- **Backward-compatible opt-in persistence:**
  - Persist `custom_title`, `color_tag`, and `pinned` as optional fields on `PersistedTab` in `workspace-state.json` when `[workspace].restore_session = true` ([ADR 0132](./0132-opt-in-workspace-layout-and-session-restoration.md)). Legacy snapshots missing those fields default to `None` / `None` / `false`; unknown color tag strings degrade to `None`; restored pinned tabs re-enter their container's pinned zone.

## Consequences

- Critical tabs keep stable user-chosen titles, chrome-consistent color tags, container-scoped top placement, and modal close protection without affecting non-last-pane closes, natural shell exits, or `TabGroup` membership.
- `harbor-ipc` `PROTOCOL_VERSION` advances to `34`; `harbor ctl ls` metadata inspection (`custom_title`, `color_tag`, `pinned`) and `harbor ctl tab` mutation (`ControlRequest::Tab` / `ControlResponse::Tab`, rejecting color updates on grouped tabs) share IPC v34 and reuse `ServerTab` metadata, `normalize_tab_title`, `set_tab_pinned`, and `TabColorTagDto` without duplicating validation or ordering logic ([ADR 0139](./0139-cli-control-plane-over-harbor-ipc.md)).
- In `tab_popup.rs`, embedding the custom swatch row between `top_menu` and `bottom_menu` inside a `Column` creates two separate `Menu` widgets; mouse interaction and `Esc` dismissal work across both, while arrow-key traversal stays scoped to the focused `Menu`.
