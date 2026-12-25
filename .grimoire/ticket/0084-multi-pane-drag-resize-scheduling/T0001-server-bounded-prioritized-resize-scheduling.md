# Server bounded prioritized resize scheduling

**Ticket ID:** T0001
**Source:** [0084-multi-pane-drag-resize-scheduling.md](../../spec/0084-multi-pane-drag-resize-scheduling.md) (Issue `#381`, [ADR 0059](../../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0095](../../adr/0095-event-driven-resize-barrier-and-shared-reader-dispatch.md), [ADR 0096](../../adr/0096-bounded-multi-tab-resize-scheduling.md))
**Status:** Done

## Goal

Move `harbor-server` onto `harbor-terminal`'s existing host-driven resize scheduling so incoming `ResizePanes` updates record latest intent without blocking one server loop turn on synchronous reflow/PTY resize across every pane, and pending ready resizes advance with bounded per-turn work in strict focus/visibility priority order.

## Affected Surfaces

- `crates/harbor-server/src/workspace/session.rs` (`spawn_session_with_profile`)
- `crates/harbor-server/src/workspace/commands.rs` (`resize_panes`, `poll_pending_resizes`, `earliest_deadline`)
- `crates/harbor-server/src/workspace.rs` (round-robin scheduling state for background tabs)
- `crates/harbor-server/src/runtime.rs` (main-loop wait timeout while additional `ReadyToCommit` sessions remain)
- `crates/harbor-server/src/workspace/tests.rs` (unit/workspace scheduling tests)

## Approach

- Call `terminal.use_host_resize_scheduling()` when creating every server session terminal in `spawn_session_with_profile`.
- Update `ServerWorkspace::resize_panes` to call `session.terminal.request_resize(target)` instead of synchronous `resize_if_changed(target)`, preserving intent-vs-committed separation ([ADR 0096](../../adr/0096-bounded-multi-tab-resize-scheduling.md)) and yielding cleanly to configuration-owned barriers ([ADR 0059](../../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md)). Log failures cleanly without dropping newer intent for other sessions.
- Replace the unordered `HashMap` sweep in `ServerWorkspace::poll_pending_resizes` with a priority-ordered, bounded scheduler:
  1. Focused pane (including expanded scratchpad session when active/focused).
  2. Other visible panes in the active tab.
  3. Background tab panes selected via a fair round-robin cursor stored on `ServerWorkspace`.
- Advance at most `1` `ReadyToCommit` session per server loop turn via `drain_pty()` / `advance_resize()`, emitting `TerminalUpdate` messages when geometry commits or output was parsed while a client is attached.
- Update `ServerWorkspace::earliest_deadline` and/or the `runtime.rs` loop timeout calculation so remaining `ReadyToCommit` sessions trigger prompt wakeups without starving `ClientMessage` or `PtyOutput` processing.
- Keep `ClientMessage::ResizePanes` and `ServerMessage` wire contracts unchanged.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0003 (E2E tests require server bounded/prioritized resize scheduling).
- **Coordination risks:** Disjoint crates from T0002; no shared production files. Must preserve existing `harbor-terminal` barrier/configuration APIs without modifying `harbor-terminal`.

## Acceptance

- [x] All server sessions enable `Terminal::use_host_resize_scheduling()`.
- [x] `ServerWorkspace::resize_panes` publishes latest targets via `request_resize` and does not synchronously run geometry/reflow/PTY transactions for all panes inside one turn.
- [x] `poll_pending_resizes` advances at most `1` `ReadyToCommit` session per turn in priority order: focused pane (including active scratchpad) → other visible panes in the active tab → background tab panes via fair round-robin.
- [x] Remaining `ReadyToCommit` sessions cause a short server-loop timeout so secondary and background panes converge promptly without starving client input or PTY output.
- [x] Pre-ACK/post-ACK barrier ordering ([ADR 0095](../../adr/0095-event-driven-resize-barrier-and-shared-reader-dispatch.md)), intent-vs-committed separation including returning to an earlier size ([ADR 0096](../../adr/0096-bounded-multi-tab-resize-scheduling.md)), and configuration-owned barrier precedence ([ADR 0059](../../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md)) are preserved.
- [x] Unit tests in `crates/harbor-server/src/workspace/tests.rs` verify priority order, per-turn commit bound, background round-robin fairness, intent preservation, and prompt deadline wakeup.

## Out of Scope

- Changing `harbor-terminal` reflow algorithms or moving resize/PTY work onto worker threads (rejected by [ADR 0096](../../adr/0096-bounded-multi-tab-resize-scheduling.md)).
- Client-side drag throttling or `SplitPane` widget changes (handled in T0002).
- IPC protocol changes or `PROTOCOL_VERSION` bumps.
