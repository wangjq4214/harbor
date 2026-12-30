# Floating Scratchpad Terminal Lifecycle and Overlay Layering

**Status:** Active
**Date:** 2026-12-23
**Applies to:** `crates/harbor-server/src/workspace/scratchpad.rs`, `crates/harbor-app/src/scratchpad.rs`, `crates/harbor-app/src/scratchpad/geometry.rs`, `crates/harbor-app-ui/src/scratchpad.rs`
**Enforced by:** `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-app-ui/src/workspace/tests/scratchpad.rs`
**Revisit when:** Scratchpad persists across cold restarts or participates directly in PopupSlot.
**Extends:** [ADR 0063](./0063-root-composable-escape-and-quiet-configuration-notices.md), [ADR 0069](./0069-command-palette-source-aware-availability-and-focus.md), [ADR 0070](./0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0076](./0076-native-liquid-glass-material-port.md), [ADR 0077](./0077-extensible-exclusive-application-popups.md), [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0116](./0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0121](./0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0125](./0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md), [ADR 0130](./0130-widget-runtime-driven-animation-api.md), [ADR 0132](./0132-opt-in-workspace-layout-and-session-restoration.md)
**Note (2026-12-30):** Scratchpad lifecycle actions moved from `workspace/topology.rs` into `crates/harbor-server/src/workspace/scratchpad.rs`, and client rect/edge geometry moved into `crates/harbor-app/src/scratchpad/geometry.rs` (re-exported from `scratchpad.rs`) with unchanged isolation and tab-promotion semantics.

## Context

Harbor manages terminal sessions in `harbor-server` (`TabManager` tabs and binary split pane trees) and renders transient modals through single-slot `PopupSlot` exclusivity ([ADR 0077](./0077-extensible-exclusive-application-popups.md)). Adding a single window-wide floating scratchpad terminal (#296) introduces three architectural tensions that must be resolved consistently across server state, overlay layering, and minimized chrome:

1. **Session persistence vs. layout isolation:** The scratchpad PTY must stay alive across tab switches and frontend client detach/reattach while `harbor-server` runs, and support lossless promotion into a regular tab without disturbing existing tabs or persisting across cold restarts.
2. **Modal stacking vs. outside-click collapse:** Using `PopupSlot` would force a choice between keeping the scratchpad open and opening `Command Palette`, `In-Window Confirmation Overlay` (e.g., multiline paste / OSC 52 confirmation), or `Quick Save`. Meanwhile, clicking directly on the underlying workspace or tab rail should collapse the floating terminal without intercepting `Esc` from TUI programs running inside it.
3. **Minimized corner pill coexistence:** When the tab rail is in `Hidden` mode, Harbor already shows a top-left (`Start, Start`, `8dp`) floating glass button that fades into idle ghost glass after `2500ms` and expands along the left edge on hover. Adding a second always-visible or adjacent floating icon would create clutter and popover overlap.

## Decision

- **Server-owned scratchpad slot excluded from cold-start persistence:**
  - `harbor-server` stores at most one window-level `scratchpad: Option<ServerSession>` on `Workspace`, separate from `tabs` and `rail_order`, synchronized over `harbor-ipc` (`PROTOCOL_VERSION` bumped from `16` to `17`).
  - The scratchpad reuses `ServerSession`, `SessionIdDto`, `ExternalSurface`, `TerminalWidgetBridge`, and `SharedTerminalRenderResources` ([ADR 0125](./0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md)).
  - Launching the scratchpad uses default `[shell]` settings and inherits the active pane's validated local CWD (`[shell].working_directory` → `~` fallback).
  - **Promote to Tab** moves the live `ServerSession` directly into a newly activated regular `ServerTab` without interrupting or restarting the PTY and calls `mark_workspace_state_dirty`.
  - Cold-start `Workspace Session Persistence` (`workspace-state.json`, [ADR 0132](./0132-opt-in-workspace-layout-and-session-restoration.md)) excludes `scratchpad`; users promote to a tab when permanent persistence is desired.
- **Dedicated `Portal` layer below `PopupSlot` and clean input routing:**
  - The expanded scratchpad renders via `Portal` ([ADR 0063](./0063-root-composable-escape-and-quiet-configuration-notices.md)) **outside `PopupSlot`**: above the workspace and tab rail, and **below `PopupSlot` modals**, so opening modals above the scratchpad never collapses it.
  - Direct pointer clicks on the underlying workspace or tab rail collapse the floating window to its minimized corner pill while keeping the PTY alive; clicking the header Close button or exiting the shell terminates the session and removes the pill.
  - When the floating terminal has focus, `Esc` and terminal keys route exclusively to its PTY without leaking to underlying panes.
  - `app.toggle-scratchpad` defaults to `Ctrl+Shift+J` (customizable via `[keybindings]`). In v1, `Ctrl+F` search remains scoped to the main workspace.
- **Bottom-right minimized corner pill reusing `Hidden` Tab Rail ghost fade:**
  - The minimized corner pill is rendered at the **bottom-right (`End, End`, `8dp`)**, diagonally opposite the top-left `Hidden` Tab Rail button so the two never collide even when the Tab Rail popover expands.
  - The pill is visible **only while a live scratchpad session exists and is minimized** (absent when closed or expanded).
  - It reuses `GlassAppearance::hidden_rail_button_for(appearance, ghost_progress)` with a `2500ms` idle delay and `220ms EaseInOut` ghost transition ([ADR 0130](./0130-widget-runtime-driven-animation-api.md)), waking on hover or scratchpad unread/attention activity and honoring opaque/reduced-transparency and high-contrast fallbacks ([ADR 0121](./0121-application-appearance-presets-and-accessibility-fallbacks.md)).

## Consequences

- Scratchpad PTYs survive tab switches and hot client reattach with zero impact on pane split trees or `Broadcast Input` state, and promote seamlessly into regular tabs.
- `PopupSlot` keeps single-slot modal exclusivity while still functioning over an open scratchpad (e.g., for paste confirmation or Command Palette).
- Minimized scratchpad chrome stays visually quiet via on-demand visibility, diagonal corner separation from the `Hidden` Tab Rail trigger, and shared idle-ghost fading.
- Supporting `Ctrl+F` inside the floating scratchpad is deferred as a separate follow-up capability rather than coupled to the initial `harbor-ipc` v17 lifecycle work.
