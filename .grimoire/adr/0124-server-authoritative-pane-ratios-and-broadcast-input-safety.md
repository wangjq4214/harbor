# Server-Authoritative Pane Ratios and Broadcast Input Safety

**Status:** Active
**Date:** 2026-12-19
**Applies to:** `crates/harbor-server/src/workspace/pane_tree.rs`, `crates/harbor-server/src/workspace/panes.rs`, `crates/harbor-server/src/workspace/commands.rs`, `crates/harbor-app-ui/src/workspace/`
**Enforced by:** `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-app-ui/tests/pane_layout.rs`
**Revisit when:** Split ratios stop being server-authoritative or broadcast input permits silent/maximized/single-pane mirroring.
**Extends:** [ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0116](./0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0121](./0121-application-appearance-presets-and-accessibility-fallbacks.md)
**Note (2026-12-30):** Server-side pane actions moved from `workspace/topology.rs` into `crates/harbor-server/src/workspace/panes.rs` (with broadcast input fan-out in `crates/harbor-server/src/workspace/commands.rs`) with unchanged ratio and safety invariants.

## Context

Harbor's split-pane workspaces live authoritatively in `harbor-server` (`ServerTab.tree: PaneNodeDto`) and synchronize over `harbor-ipc` ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)). Extending split-pane ergonomics with spatial directional focus, keyboard divider resizing, and broadcast input exposes three architectural constraints:

1. **Client-only divider state diverges from server topology:** Previously, dragging a `SplitPane` divider updated only the frontend `SplitController` without reporting the new ratio back to `harbor-server`, so topology broadcasts or client reattach reverted user adjustments and prevented server-side keyboard resizing and spatial focus from observing current layout proportions.
2. **Shortcut conflict on `Ctrl+Shift+Arrow`:** `Ctrl+Shift+Up` and `Ctrl+Shift+Down` are already bound to `shell.previous-prompt` and `shell.next-prompt` ([ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md)).
3. **Silent or single-pane broadcast input is hazardous:** Mirroring destructive or interactive shell input across panes without unmistakable visual indication or lifecycle guards risks unintended commands against hidden maximized siblings or surviving panes.

## Decision

- **Server-authoritative split ratios (`0.05..=0.95`):** Both keyboard directional resizing (`app.resize-pane-{left,right,up,down}`, `Alt+Shift+Arrow`, stepping the nearest matching-axis ancestor `PaneNodeDto::Split` by `±0.05`) and frontend mouse divider drags synchronize split ratios to `harbor-server` over `harbor-ipc`. `ServerTab.tree` remains the single authoritative source across topology updates and client reattach. *(Note 2026-12-24: keyboard resize stepping was refined to viewport-adaptive logical-dp stepping with `0.05` fallback in [ADR 0143](./0143-adaptive-keyboard-pane-resize-stepping.md).)*
- **Deterministic server-side spatial focus:** `app.focus-pane-{left,right,up,down}` (`Alt+Arrow`) compute normalized `[0.0..1.0] × [0.0..1.0]` pane rectangles directly from `ServerTab.tree`, prefer maximum perpendicular overlap and then shortest edge distance, and clamp at outer edges without wrapping.
- **Opt-in per-tab broadcast input with safety shutoffs and mandatory warning chrome:**
  - `ServerTab` owns `broadcast_input: bool` (default `false`), toggled explicitly via `app.toggle-broadcast-input` (unbound by default, available only when `panes.len() > 1` and `maximized_pane.is_none()`).
  - While active, `harbor-server` fans out `TerminalEvent::Keyboard` (keys and committed `TerminalKeyboardEvent::Ime`) and confirmed `PasteText` to every pane in that tab while keeping `Preedit`, pointer/mouse, selection, scroll, search, and other tabs strictly isolated.
  - Entering `PaneActionDto::Maximize` or dropping to `<= 1` pane automatically clears `broadcast_input = false` and broadcasts `WorkspaceTopologyChanged`.
  - No silent broadcast mode is permitted: active broadcast tabs must always render high-contrast pane warning borders, a persistent `BROADCAST` badge with a one-click turn-off control, and a tab-rail indicator using `view!` ([ADR 0116](./0116-prefer-view-macro-for-application-ui-composition.md)) and appearance/accessibility tokens ([ADR 0121](./0121-application-appearance-presets-and-accessibility-fallbacks.md)).

## Consequences

- Keyboard and mouse split resizing never overwrite each other across topology updates or `harbor.exe` detach/reattach.
- Broadcast input cannot silently remain active behind a maximized pane or after closing splits down to a single pane, and always presents unmistakable visual chrome.
- Extending `PaneActionDto` and `TabSummaryDto` requires bumping `harbor-ipc` `PROTOCOL_VERSION` from `8` to `9`.
