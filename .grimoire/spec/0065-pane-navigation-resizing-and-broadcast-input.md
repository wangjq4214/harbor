# Spatial Pane Navigation, Keyboard Divider Resizing, and Broadcast Input

**Spec ID:** 0065
**Status:** Draft
**Date:** 2026-12-19
**Sources:** GitHub Issue #267 (https://github.com/wangjq4214/harbor/issues/267), Conversation refinement (2026-12-19), [Spec 0056](./0056-pane-workspace.md), [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md).

## Requirements

- **R1 — Command catalog & default bindings (`harbor-app`):**
  - Register nine palette-visible `AppCommand::Pane(PaneCommand)` entries in `build_command_registry` (`crates/harbor-app/src/command.rs`):
    - `app.focus-pane-left` — default shortcut `Alt+Left`
    - `app.focus-pane-right` — default shortcut `Alt+Right`
    - `app.focus-pane-up` — default shortcut `Alt+Up`
    - `app.focus-pane-down` — default shortcut `Alt+Down`
    - `app.resize-pane-left` — default shortcut `Alt+Shift+Left`
    - `app.resize-pane-right` — default shortcut `Alt+Shift+Right`
    - `app.resize-pane-up` — default shortcut `Alt+Shift+Up`
    - `app.resize-pane-down` — default shortcut `Alt+Shift+Down`
    - `app.toggle-broadcast-input` — default unbound (`None`)
  - All nine commands participate in `[keybindings.*]` TOML override resolution (`resolve_keybindings` / `validate_keybindings`) per [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md) and Command Palette availability/focus rules per [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md): unavailable when preconditions are unmet (e.g., single-pane tab or maximized pane), and successful/no-op invocations emit no toast notice and restore focus to the active terminal.
- **R2 — Spatial directional pane focus:**
  - `app.focus-pane-{left,right,up,down}` navigate from `tab.focused_pane` using deterministic normalized layout geometry (`[0.0..1.0] × [0.0..1.0]`) derived from `ServerTab.tree: PaneNodeDto` and each `Split`'s authoritative `ratio`.
  - Navigation is strictly directional and edge-clamped (no wrap-around, unlike creation-order `app.next-pane` / `app.previous-pane`): select the nearest candidate pane strictly in the requested direction, preferring maximum perpendicular overlap and breaking ties by shortest edge distance.
  - No-op (and disabled in the Command Palette) when the active tab has `<= 1` pane or has a maximized pane (`maximized_pane.is_some()`).
- **R3 — Keyboard divider resizing & authoritative server ratio sync:**
  - `app.resize-pane-{left,right,up,down}` locate the nearest ancestor `PaneNodeDto::Split` of `tab.focused_pane` along the matching axis (`Horizontal` for Left/Right, `Vertical` for Up/Down), step its `ratio` by `±0.05` (moving the divider toward the requested direction), clamp to `0.05..=0.95`, and broadcast `WorkspaceTopologyChanged`.
  - No-op if the active tab has `<= 1` pane, is maximized, or has no ancestor split along the requested axis.
  - Frontend mouse divider drags on `SplitPane` synchronize the updated `ratio` back to `harbor-server` over IPC so mouse and keyboard resizing share one authoritative server `PaneNodeDto` state and survive topology refreshes and client reattach.
- **R4 — Opt-in per-tab broadcast input & safety shutoffs:**
  - `ServerTab` owns `broadcast_input: bool` (default `false`), mirrored to clients via `TabSummaryDto::broadcast_input`.
  - `app.toggle-broadcast-input` is only available and effective when the active tab has `> 1` pane and `maximized_pane.is_none()`.
  - Automatic safety shutoff: whenever a tab's pane count drops to `<= 1` (via close or shell exit) or a pane is maximized (`PaneActionDto::Maximize`), `harbor-server` automatically resets `broadcast_input = false` and emits `WorkspaceTopologyChanged`.
  - Input routing while `broadcast_input == true`: `harbor-server` mirrors `TerminalEvent::Keyboard` (key press/release and committed IME `TerminalKeyboardEvent::Ime`) and `ClientMessage::PasteText` (after the existing frontend multiline paste confirmation gate) to all panes in the active tab, emitting `TerminalUpdate`s for every affected session.
  - Isolation: `TerminalEvent::Preedit` stays local to the focused pane; pointer/mouse events, text selection, scrollback navigation, search, and other tabs remain pane/tab-local.
- **R5 — Unmistakable visual broadcast warning chrome:**
  - No implicit or silent broadcast mode is permitted. When `broadcast_input == true` on the active tab:
    - Render a high-contrast warning border around every participating pane in the tab using theme/accessibility tokens per [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md) and `harbor_widget::view!` per [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md).
    - Display a persistent `BROADCAST` warning badge/banner with a one-click control that dispatches `app.toggle-broadcast-input` to disable broadcast immediately.
    - Display a broadcast indicator on the active tab row in the vertical tab rail.
- **R6 — Bilingual documentation:**
  - Update [docs/app/panes.md](../../docs/app/panes.md), [docs/zh-CN/app/panes.md](../../docs/zh-CN/app/panes.md), [docs/app/commands.md](../../docs/app/commands.md), and [docs/zh-CN/app/commands.md](../../docs/zh-CN/app/commands.md) for directional focus, keyboard divider resizing, and broadcast input behavior and defaults per [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md).

## Solution

Extend `AppCommand::Pane(PaneCommand)` in `harbor-app` with nine commands and bump `harbor-ipc` `PROTOCOL_VERSION` from `8` to `9` to carry directional focus, directional resize, split ratio sync, and broadcast toggle actions plus `TabSummaryDto::broadcast_input`. `harbor-server` computes deterministic normalized pane rectangles directly from `ServerTab.tree` for spatial focus and ancestor-split ratio stepping, maintains per-tab `broadcast_input` with automatic single-pane/maximize shutoffs, and fans out keyboard/IME/paste input across all sessions in a broadcast-active tab. On the client, `SplitPane` divider drags report ratio updates back to `harbor-server`, and `harbor-app-ui` composes unmistakable warning borders, a persistent `BROADCAST` badge with one-click turn-off, and a tab-rail indicator using `view!`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Command Registry & Palette | `crates/harbor-app/src/command.rs`, `workspace/palette.rs` | Unique stable IDs, non-conflicting default chords, multi-pane/unmaximized predicates | Nine `PaneCommand` descriptors, `[keybindings.*]` overrides, and Command Palette availability/focus handling |
| IPC Protocol | `crates/harbor-ipc/src/lib.rs`, `protocol.rs`, `codec.rs` | `PROTOCOL_VERSION = 9`, `PaneActionDto`, `TabSummaryDto` | Directional focus/resize, split ratio sync, and broadcast toggle actions plus `broadcast_input: bool` in topology snapshots |
| Server Topology & Geometry | `crates/harbor-server/src/workspace/topology.rs` | `ServerTab.tree: PaneNodeDto`, `focused_pane`, `maximized_pane` | Normalized `[0..1]` pane rects, edge-clamped directional focus, nearest-ancestor-split `±0.05` stepping, and authoritative ratio storage |
| Client SplitPane & Ratio Sync | `crates/harbor-widget/src/widgets/split_pane.rs`, `src/remote_session/` | `SplitController` drag commits, split tree path/identity | Syncs mouse-dragged split ratios back to `harbor-server` without feedback loops |
| Server Broadcast Input Routing | `crates/harbor-server/src/workspace/commands.rs`, `topology.rs` | `ServerTab.broadcast_input`, `TerminalInput` / `PasteText` | Per-tab keyboard/IME/paste fan-out across sibling sessions, pointer/search/preedit isolation, and single-pane/maximize auto-shutoff |
| Broadcast Warning Chrome | `crates/harbor-app-ui/src/workspace.rs`, `tab_rail.rs`, `appearance/` | Projected tab `broadcast_input: bool`, theme/accessibility tokens | `view!`-composed high-contrast warning border around panes, persistent `BROADCAST` badge with one-click disable, and rail indicator |
| Bilingual User Documentation | `docs/app/{panes,commands}.md`, `docs/zh-CN/app/{panes,commands}.md` | Delivered IDs, shortcuts, and semantics | Synchronized English and Simplified Chinese documentation |

## End-to-End Tests

### E1 — Spatial directional pane focus navigates geometrically and clamps at edges
- **Given:** A tab split into an asymmetric nested layout (e.g., left pane split vertically, right pane full height) with at least three panes and non-maximized state.
- **When:** The user invokes `app.focus-pane-left`, `app.focus-pane-right`, `app.focus-pane-up`, and `app.focus-pane-down` (`Alt+Left/Right/Up/Down`) and presses past outer edges.
- **Then:** Focus moves strictly to the nearest geometric neighbor preferring perpendicular overlap, never wraps around outer edges, and does nothing when maximized or on a single-pane tab.

### E2 — Keyboard divider resizing and mouse dragging share authoritative server ratios
- **Given:** A split tab with visible panes and `focused_pane` inside nested horizontal and vertical splits.
- **When:** The user resizes via `Alt+Shift+Arrow` (`app.resize-pane-*`), then drags a divider with the mouse, then opens/closes another pane or detaches and reattaches `harbor.exe`.
- **Then:** Keyboard resizing moves the nearest matching-axis ancestor split by `±0.05` within `0.05..=0.95`; mouse drag updates the server `PaneNodeDto` ratio; topology broadcasts and client reattach preserve both keyboard-adjusted and mouse-dragged ratios.

### E3 — Broadcast input routes keyboard, IME commit, and paste across tab panes while isolating pointer/scroll/search
- **Given:** A multi-pane tab with `broadcast_input = true` alongside a second multi-pane tab with `broadcast_input = false`.
- **When:** The user types keys, commits IME text, pastes text (including multiline confirmation), scrolls/clicks with the mouse, and searches within the active pane.
- **Then:** Keyboard events, committed IME text, and approved paste payloads are delivered to every pane in the broadcast-active tab (updating all their projections), while `Preedit`, pointer/selection, scroll, search, and the inactive tab remain isolated.

### E4 — Broadcast safety shutoffs engage automatically on single-pane transition or maximize
- **Given:** A multi-pane tab with `broadcast_input = true`.
- **When:** The user closes panes or a shell exits until only one pane remains, or separately maximizes a pane (`Ctrl+Shift+M`).
- **Then:** `harbor-server` immediately clears `broadcast_input = false` and broadcasts `WorkspaceTopologyChanged`, preventing single-pane or hidden-sibling silent broadcast.

### E5 — Unmistakable visual broadcast chrome and one-click shutoff
- **Given:** A multi-pane tab where `app.toggle-broadcast-input` is toggled on via Command Palette (or user binding).
- **When:** The UI renders the active workspace and vertical tab rail, and the user clicks the `BROADCAST` warning badge/control.
- **Then:** Every pane in the tab renders the high-contrast warning border, the persistent `BROADCAST` badge and tab-rail indicator are visible, and clicking the one-click turn-off control disables broadcast input immediately and restores focus to the active terminal.

### E6 — Keybinding overrides and Command Palette availability enforce preconditions
- **Given:** Custom `[keybindings.*]` overrides in `config.toml` and tabs in single-pane, multi-pane, and maximized states.
- **When:** The user opens the Command Palette or triggers overridden shortcuts.
- **Then:** Effective shortcuts (and `Unbound` for `app.toggle-broadcast-input` by default) appear accurately, directional focus/resize/broadcast rows are disabled when `panes.len() <= 1` or `maximized_pane.is_some()`, and successful invocations restore active terminal focus without toast notices.

## Decisions

- **Choice:** Use `Alt+Left/Right/Up/Down` for directional focus, `Alt+Shift+Left/Right/Up/Down` for keyboard divider resizing, and leave `app.toggle-broadcast-input` unbound by default.
  - **Reason/source:** `Ctrl+Shift+Up`/`Down` are already bound to `shell.previous-prompt` / `shell.next-prompt` (`crates/harbor-app/src/command.rs`); `Alt+Arrow` / `Alt+Shift+Arrow` avoid binding conflicts and keeping broadcast opt-in via palette or explicit config prevents accidental multi-pane input ([ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md)).
- **Choice:** Model directional resizing as four directional commands (`app.resize-pane-left/right/up/down`, `±0.05` step) and synchronize mouse divider drags back to `harbor-server`.
  - **Reason/source:** Keeps `harbor-server` authoritative over `PaneNodeDto` ratios per [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md) so keyboard and mouse adjustments never overwrite each other on topology updates or client reattach.
- **Choice:** Store `broadcast_input: bool` per `ServerTab`, broadcast keyboard + IME commit + paste, and automatically clear `broadcast_input` when pane count drops to `<= 1` or a pane is maximized.
  - **Reason/source:** Server-side per-tab ownership guarantees routing consistency across reattach while preventing hidden-pane or single-pane surprises per Issue #267's explicit non-goal against implicit/silent broadcast.

## Test Plan

- **Command registry & keybindings (`crates/harbor-app`):** Verify unique IDs, default chords (`Alt+Arrow`, `Alt+Shift+Arrow`, unbound `app.toggle-broadcast-input`), `[keybindings.*]` overrides, and Command Palette availability predicates.
- **IPC codec (`crates/harbor-ipc`):** Verify `PROTOCOL_VERSION == 9` and round-trip serialization for all new `PaneActionDto` variants and `TabSummaryDto::broadcast_input`.
- **Server topology & routing (`crates/harbor-server`):** Unit/integration tests for normalized pane rectangle calculation, overlap/edge-distance tie-breaking, outer-edge clamping, ancestor-split ratio stepping and clamping, mouse ratio sync, broadcast keyboard/IME/paste fan-out, pointer/preedit/search isolation, and auto-shutoff on close/exit/maximize.
- **UI & GPU verification (`crates/harbor-app-ui`, `tests/client_server_e2e.rs`):** Mounted/WARP (`HARBOR_TEST_GPU=dx12-warp`) tests for `BROADCAST` warning border/badge rendering, one-click shutoff, and `SplitPane` drag ratio sync; client-server E2E round-trips.
- **Quality gates:** Run `pwsh -NoProfile -File scripts/dev/check_quick.ps1`, `cargo clippy --all-targets --all-features -- -D warnings`, and `cargo test --workspace`.

## Out of Scope

- Implicit or silent broadcast input mode without visible chrome borders and badge indication (explicit non-goal of Issue #267).
- Persisting split ratios or broadcast state across a full `harbor-server` daemon restart (pane layouts remain server-session lifetime only per [Spec 0056](./0056-pane-workspace.md)).
- Wrapping directional focus across outer tab boundaries or broadcasting pointer/mouse/scroll/search actions across panes.
