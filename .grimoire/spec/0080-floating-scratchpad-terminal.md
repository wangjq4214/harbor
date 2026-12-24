# Floating Scratchpad Terminal

**Spec ID:** 0080
**Status:** Draft
**Date:** 2026-12-23
**Sources:** [Issue #296](https://github.com/wangjq4214/harbor/issues/296), parent tracker #275, conversation refinement decisions, [CONTEXT.md](../CONTEXT.md), [ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0076](../adr/0076-native-liquid-glass-material-port.md), [ADR 0077](../adr/0077-extensible-exclusive-application-popups.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0125](../adr/0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md), [ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md), [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)

## Requirements

1. **Single window-level, server-owned scratchpad session:**
   - Maintain at most one floating scratchpad `ServerSession` per window inside `harbor-server`, independent of `tabs` and `rail_order`.
   - Switching tabs, rearranging panes, or detaching/reattaching the frontend client while `harbor-server` remains running must preserve the live scratchpad PTY, screen state, and scrollback without altering any tab's pane tree.
   - Launch the scratchpad using the default `[shell]` configuration; initial working directory inherits the active pane's validated local CWD, falling back to `[shell].working_directory` and then `~`.
   - Exclude the scratchpad from opt-in cold-start `Workspace Session Persistence` (`workspace-state.json` under `[workspace].restore_session`); users promote the scratchpad to a regular tab when they want persistent workspace layout tracking.
2. **Floating geometry, drag, and resize:**
   - When opened for the first time in a session, present the scratchpad as a centered / lower-center floating window styled with `Native Glass Material` (`GlassAppearance`, `12dp` outer radius).
   - Support dragging via a compact top bar/handle (covering the full header bar area outside the action buttons) and resizing via 8-way edges and corners, clamped to the main window bounds.
   - Persist drag and resize anchor state (`origin` + `start_rect`) across UI rebuilds so continuous multi-frame pointer and touchpad drags update smoothly (`start_rect + (pos - origin)`) without dropped deltas or drift.
   - Remember the user's last size and position for the duration of the session across minimize/restore cycles, re-clamping if the main window shrinks.
   - Wrap the inset terminal surface inside a concentric rounded `DecoratedBox` (`6dp` radius with `ClipBehavior::AntiAlias`) backed by an opaque fill matching `[colors].background` (`alpha = 1.0`), eliminating sharp inner corners and preventing `Light`/`Dark` glass backdrop tints from washing out translucent terminal backgrounds.
3. **Overlay layering, outside-click collapse, `Esc` pass-through, and close:**
   - Render the scratchpad in a dedicated `Portal` layer **outside `PopupSlot`**: above the workspace and tab rail, and **below `PopupSlot` modals** (Command Palette, In-Window Confirmation Overlay, Quick Save, Search Bar, Group popups) so opening a modal above the scratchpad never collapses it.
   - **Collapse / Minimize:** Clicking directly on the underlying workspace or tab rail outside the floating window, clicking the header Minimize button, or pressing `Ctrl+Shift+J` collapses the floating window into a minimized corner pill while keeping the PTY alive. Clicking the corner pill or pressing `Ctrl+Shift+J` restores the floating window with full scrollback and terminal focus.
   - **Never intercept `Esc`:** When the scratchpad terminal has focus, `Esc` and all terminal input route cleanly to the scratchpad PTY without leaking to underlying panes or closing the floating window.
   - **Close:** Clicking the header Close button, invoking the close command, or exiting the child shell process terminates the scratchpad session cleanly and removes both the floating window and the corner pill.
4. **Bottom-right minimized corner pill & coexistence with Hidden Tab Rail:**
   - Position the minimized corner pill at the **bottom-right (`End, End`, `insets: 8dp`)**, diagonally opposite the top-left (`Start, Start`, `8dp`) `Hidden` Tab Rail floating button so the two never overlap or collide even when the Hidden Tab Rail expands into its left-edge popover.
   - Show the corner pill **only while a scratchpad session is alive and minimized**; keep it absent when closed or expanded.
   - Reuse the `Hidden` Tab Rail button's visual treatment and idle-fade behavior: `GlassAppearance::hidden_rail_button_for(appearance, ghost_progress)` with a `2500ms` idle delay (`HIDDEN_BUTTON_IDLE_DELAY`) and `220ms EaseInOut` (`RAIL_GHOST_TRANSITION`) fading to idle ghost glass, waking immediately on pointer hover or scratchpad unread/attention activity, and honoring opaque/reduced-transparency, high-contrast, and `Theme.reduced_motion` accessibility fallbacks.
5. **Promote to Tab:**
   - Provide a **Promote to Tab** button on the floating scratchpad header (and an equivalent Command Palette command) that moves the live server-owned `ServerSession` into a newly created regular `ServerTab` in the tab rail, activates the new tab, closes/clears the floating overlay and corner pill without interrupting or restarting the PTY, and marks workspace state dirty for `Workspace Session Persistence`.
6. **Commands, keybinding, and composition invariants:**
   - Register `app.toggle-scratchpad` (`Ctrl+Shift+J` by default, customizable via `[keybindings]`), plus Command Palette entries for toggling, promoting to a tab, and closing the scratchpad.
   - Reuse `SessionIdDto`, `ExternalSurface`, `TerminalWidgetBridge`, and `SharedTerminalRenderResources`.
   - Compose new UI chrome with `harbor_widget::view!` ([ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)), style with `GlassAppearance` and appearance tokens ([ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)), and drive hover/fade transitions with `Widget Animation` ([ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md)).

## Solution

- **Server & IPC (`crates/harbor-ipc`, `crates/harbor-server`):**
  - Bump `harbor-ipc::PROTOCOL_VERSION` from `16` to `17` and extend `WorkspaceTopologyDto` and client action messages with a dedicated scratchpad slot (`Option<SessionIdDto>` / scratchpad summary metadata) and lifecycle actions: toggle/ensure-open, close, and promote-to-tab.
  - Store `scratchpad: Option<ServerSession>` on `Workspace` in `crates/harbor-server/src/workspace.rs`, separate from `tabs` and `rail_order`.
  - Reuse existing `ServerSession` spawning, PTY output/resize/input routing, attention/unread tracking, and clean shutdown on child exit; omit `scratchpad` from `workspace-state.json` snapshots.
  - On Promote to Tab, transfer ownership of the `ServerSession` directly into a new `ServerTab` (appended to `tabs` / `rail_order` and activated), clear `Workspace.scratchpad`, push `WorkspaceTopologyChanged`, and call `mark_workspace_state_dirty`.
- **Application & Host (`crates/harbor-app`, `src/`):**
  - Add a scratchpad controller/state in `crates/harbor-app` tracking client presentation state (`Closed`, `Expanded`, `Minimized`), session-remembered floating bounds (default centered/lower-center geometry + window-clamped drag/resize updates), and the `2500ms` idle-ghost timer matching `rail_hover.rs`.
  - Publish `ConfigUpdateDto.palette` (`terminal_palette`) onto `WorkspaceUiController` in `src/remote_session.rs` so UI overlays render the opaque theme-matched inner terminal card and update on config reload.
  - Add `AppCommand` variants for `ToggleScratchpad` (`app.toggle-scratchpad`, default `Ctrl+Shift+J`), `PromoteScratchpadToTab`, and `CloseScratchpad`, with source-aware availability in `crates/harbor-app/src/command.rs`.
  - Route keyboard input and terminal focus in `crates/harbor-app` / `src/remote_session.rs` so an expanded, focused scratchpad receives `Esc` and all PTY keystrokes via its `TerminalWidgetBridge`, while `Ctrl+F` remains scoped to the main workspace in v1.
  - Reconcile live scratchpad session attachments on hot client reattach in `src/remote_session.rs` using `SharedTerminalRenderResources`.
- **UI Presentation (`crates/harbor-app-ui`):**
  - Mount the scratchpad `Portal` inside `crates/harbor-app-ui/src/workspace.rs` **above** the workspace/tab rail tree and **below** `render_popup_with_appearance` (`PopupSlot`), so `PopupSlot` modals render over the scratchpad without triggering outside-click collapse.
  - Build the floating window with `harbor_widget::view!` and `GlassAppearance`, featuring a full-bar top drag handle (excluding action buttons), 8-way edge/corner resize handles with `cx.use_state`-persisted drag/resize anchors across rebuilds, and an inset concentric rounded terminal card (`6dp` radius, `ClipBehavior::AntiAlias`, opaque `[colors].background` backing) hosting the `ExternalSurface`-backed `TerminalWidgetBridge`.
  - When `Minimized` and a live scratchpad session exists, render the bottom-right (`End, End`, `8dp`) corner pill reusing `GlassAppearance::hidden_rail_button_for(appearance, ghost_progress)` and `220ms EaseInOut` ghost transition.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Scratchpad wire contract | `harbor-app` / `src/remote_session` ↔ `harbor-ipc` ↔ `harbor-server` | Bumped `PROTOCOL_VERSION` (`17`), scratchpad state in `WorkspaceTopologyDto`, and scratchpad lifecycle/promote actions | Server-owned `ServerSession` spawn/close, cross-tab & reattach persistence, and lossless promote-to-tab |
| Focus, shortcuts & host bridge | `harbor-app` ↔ `src/` (`remote_session`, `shell`) ↔ `TerminalWidgetBridge` | `AppCommand` registry (`Ctrl+Shift+J`), focus ownership tracking, and `SharedTerminalRenderResources` | Clean `Esc`/PTY routing to focused scratchpad, `PopupSlot` coexistence, and `Ctrl+F` main-workspace scoping |
| Portal layering & ghost pill | `harbor-app-ui` (`workspace.rs`, `appearance.rs`) ↔ `harbor-app` | Scratchpad UI controller state, clamped rect, idle-ghost state, and `ResolvedAppearance` | Below-`PopupSlot` floating window (`Native Glass Material`), drag/resize, outside-click collapse, and bottom-right ghost-fading pill |

## End-to-End Tests

### Toggle open, CWD inheritance, and persistence across tab switches
- **Given:** An active tab whose focused pane has a validated local CWD, and a second regular tab.
- **When:** Pressing `Ctrl+Shift+J` (or invoking `Toggle scratchpad` from the Command Palette), running a command inside the scratchpad, and switching between regular tabs.
- **Then:** A single centered/lower-center `Native Glass Material` floating terminal opens focused in the inherited CWD; switching tabs leaves both the underlying tab pane trees untouched and the floating scratchpad session live.

### Drag, resize, bounds clamping, and session geometry memory
- **Given:** An expanded floating scratchpad terminal.
- **When:** Dragging its top bar continuously across multiple frames/rebuilds (including high-frequency touchpad moves), resizing via an edge/corner handle across multiple frames, collapsing to the corner pill, shrinking/restoring the main window, and reopening via `Ctrl+Shift+J`.
- **Then:** Position and size update smoothly with zero lost delta across rebuilds, stay clamped within the main window bounds, and reopen at the remembered clamped geometry.

### Concentric rounded terminal card and terminal theme inheritance
- **Given:** An expanded floating scratchpad terminal under `Light` and `Dark` appearance modes with a configured `[colors]` terminal palette.
- **When:** Inspecting the floating scratchpad's terminal area and hot-reloading `[colors].background`.
- **Then:** The inset terminal surface is clipped to a concentric `6dp` rounded rect (`ClipBehavior::AntiAlias`) with an opaque backing matching `[colors].background` (`alpha = 1.0`) rather than sharp inner corners or washed-out glass, and updates immediately when `[colors]` reloads.

### Outside-click collapse vs. `PopupSlot` modal layering and `Esc` pass-through
- **Given:** An expanded, focused floating scratchpad running a TUI program (e.g., Vim) or receiving multiline paste.
- **When:** Pressing `Esc` in the scratchpad; opening Command Palette (`Ctrl+Shift+P`) or triggering an `In-Window Confirmation Overlay` above it; and then clicking directly on the underlying terminal workspace or tab rail outside the scratchpad.
- **Then:** `Esc` routes directly to the scratchpad PTY without closing or collapsing it and without leaking to the underlying pane; `PopupSlot` modals render above the scratchpad without collapsing it; clicking directly on the underlying workspace/tab rail collapses the scratchpad to the bottom-right corner pill with the PTY kept alive.

### Bottom-right minimized corner pill, idle ghost fade, and Hidden Tab Rail coexistence
- **Given:** Both `Hidden` Tab Rail (top-left floating button) and a minimized live scratchpad (bottom-right corner pill).
- **When:** Waiting `2500ms` without interaction, then hovering the bottom-right pill (or receiving scratchpad unread/attention output), and clicking it; also repeating under `reduced_motion`, opaque, and high-contrast appearance modes.
- **Then:** Top-left and bottom-right pills occupy opposite corners with zero overlap even when the top-left Tab Rail popover expands; after `2500ms` idle the corner pill fades via `GlassAppearance::hidden_rail_button_for` (`220ms EaseInOut`), wakes on hover or attention/unread activity, and restores the scratchpad focused on click while honoring accessibility fallbacks.

### Explicit close and child shell exit cleanup
- **Given:** A live scratchpad session (either expanded or minimized).
- **When:** Clicking the header Close button, running the close command, or exiting the shell process (`exit`).
- **Then:** The server terminates/cleans up the scratchpad `ServerSession`, closes the floating overlay, and removes the bottom-right corner pill.

### Promote to Tab and hot client reattach without PTY interruption
- **Given:** A live scratchpad running an interactive process with existing scrollback.
- **When:** Clicking **Promote to Tab** (or invoking the promote command) in one run; and in another run, disconnecting and reattaching `harbor` to `harbor-server` while a scratchpad is alive.
- **Then:** Promoting moves the exact `ServerSession` into a newly activated regular tab in `tab_rail` with full scrollback and running process intact, clears the floating overlay and corner pill, and marks `workspace-state.json` dirty; hot reattach restores the live scratchpad session while cold-start `workspace-state.json` restore does not recreate a scratchpad.

## Decisions

- **Choice:** Place the minimized scratchpad corner pill at the bottom-right (`End, End`, `8dp`), shown only when a live scratchpad is minimized, and reuse `GlassAppearance::hidden_rail_button_for` with `2500ms` idle delay and `220ms EaseInOut` ghost fade.
  - **Reason/source:** Confirmed in conversation refinement; avoids corner/popover collision with the top-left `Hidden` Tab Rail button and reuses Harbor's established ghost-glass pattern (`crates/harbor-app-ui/src/appearance.rs`, `crates/harbor-app-ui/src/tab_rail/overlays.rs`, `crates/harbor-app/src/rail_hover.rs`).
- **Choice:** Layer the scratchpad in an independent `Portal` outside `PopupSlot` (above workspace/tab rail, below `PopupSlot` modals) so modals like Command Palette or Confirmation Overlay do not collapse the scratchpad.
  - **Reason/source:** Confirmed in conversation refinement; preserves `PopupSlot` single-slot exclusivity ([ADR 0077](../adr/0077-extensible-exclusive-application-popups.md)) while supporting overlays on top of the scratchpad.
- **Choice:** Bind `app.toggle-scratchpad` to `Ctrl+Shift+J` by default (customizable in `[keybindings]`), inherit active-pane local CWD on launch, and exclude scratchpad from cold-start `workspace-state.json` persistence.
  - **Reason/source:** Confirmed in conversation refinement; avoids IME conflicts on backtick and aligns with existing `Ctrl+Shift+<letter>` defaults in `crates/harbor-app/src/command.rs` and [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md).
- **Choice:** Keep `Ctrl+F` scoped to the main workspace in v1 rather than adding in-scratchpad search.
  - **Reason/source:** Confirmed in conversation refinement to bound Issue #296 scope.

## Test Plan

- **Server & IPC tests (`crates/harbor-ipc`, `crates/harbor-server`):**
  - Protocol round-trip tests for scratchpad topology fields and commands (`PROTOCOL_VERSION == 17`).
  - `Workspace` tests for scratchpad spawn CWD precedence, cross-tab isolation, PTY exit cleanup, explicit close, promote-to-tab preserving `SessionIdDto` and marking workspace state dirty, and exclusion from `workspace-state.json` snapshots.
- **Application & routing tests (`crates/harbor-app`):**
  - Keybinding registration (`Ctrl+Shift+J` default and TOML override), Command Palette availability for toggle/promote/close, clamped floating geometry persistence, `2500ms` idle-ghost state transitions, `Esc` routing to focused scratchpad, and `Ctrl+F` main-workspace scoping.
- **UI & GPU render tests (`crates/harbor-app-ui`):**
  - Portal layering (below `PopupSlot`, above workspace), multi-frame rebuild drag/resize continuity and clamping, concentric inner rounded clip (`6dp`, `ClipBehavior::AntiAlias`) with opaque `[colors].background` backing under `Light`/`Dark` appearances, outside-click collapse vs. non-collapse on `PopupSlot` interaction, bottom-right corner pill visibility/fade/wake-up, coexistence with top-left `Hidden` Tab Rail button/popover, and GPU verification via `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`.
- **Fast local gate:** `pwsh -NoProfile -File scripts/dev/check_quick.ps1`.

## Out of Scope

- In-scratchpad `Ctrl+F` find/search bar in v1 (`Ctrl+F` remains scoped to the main workspace; tracked in [Issue #363](https://github.com/wangjq4214/harbor/issues/363)).
- Cold-start persistence of scratchpad sessions in `workspace-state.json` (`[workspace].restore_session`).
- Multiple simultaneous floating scratchpads per window.
- Docking the minimized scratchpad trigger inside the Tab Rail footer.
