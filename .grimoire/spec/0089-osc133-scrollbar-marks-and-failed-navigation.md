# OSC 133 Scrollbar Pass/Fail Command Marks and Jump-to-Failed Navigation

**Spec ID:** 0089
**Status:** Draft
**Date:** 2026-12-26
**Sources:** [Issue #313](https://github.com/wangjq4214/harbor/issues/313), [Issue #271](https://github.com/wangjq4214/harbor/issues/271), User clarification conversation (2026-12-26), [ADR 0146](../adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md), [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md), [ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)

## Requirements

1. **Scrollbar pass/fail command marks and theme colors:**
   - Render pass and fail command marks on `harbor-terminal`'s scrollbar track from the existing bounded primary-buffer `OSC 133` `CommandTracker` (`MAX_COMMAND_RECORDS = 256`, backed by `ContentAnchor` per [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md) and [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md)).
   - *(Explicit assumption)* Emit marks only for commands that finished with an explicit exit code: `Finished(Some(0))` renders as a pass mark and `Finished(Some(code != 0))` renders as a fail mark; `Prompting`, `Running`, and `Finished(None)` produce no scrollbar mark.
   - Color pass marks with the active `Terminal Theme` `Palette` ANSI green (`palette.normal[2]`) and fail marks with ANSI red (`palette.normal[1]`), keeping chrome `Application Appearance Mode` tokens independent ([ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md)).
   - Position marks proportionally along the scrollbar track from their projected primary-buffer prompt/command generation relative to total primary rows (`rows + scroll_count`). Reflow, scrollback eviction, `ClearScrollback`, and `RIS` update or clear marks cleanly without stale positions.
   - *(Explicit assumption)* Share the scrollbar's visibility lifecycle across regular panes and the `Floating Scratchpad Terminal` ([ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)): display marks only on the primary screen when `scroll_count > 0 && !is_alt` and at least one pass/fail mark exists; hide marks on the alternate screen ([ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md)), when `scroll_count == 0`, or when no `OSC 133` pass/fail markers exist.
   - Do not alter terminal cell row rendering or add per-row gutter indicators ([ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md)), do not rely on non-standard shell wrappers (ordinary shells without `OSC 133` must work cleanly), and do not add `config.toml` keys in v1.
   - *(Explicit assumption)* When pass and fail marks visually overlap on the same track pixel rows, draw fail marks above pass marks so failures remain visible.

2. **Interactive scrollbar mark click-to-jump:**
   - Left-clicking a rendered pass/fail mark on the scrollbar track jumps directly to that command's anchor (scrolling it into view and suppressing scroll snap when `view_offset > 0`, matching `previous_prompt` / `next_prompt`) and updates `focused_command_id` to that command.
   - When multiple dense marks overlap within the click hit target, fail marks take priority over pass marks.
   - *(Explicit assumption)* Within the same priority tier on a click hit target, the mark closest to the click Y coordinate wins, breaking ties in favor of the most recent command.
   - *(Explicit assumption)* `ScrollbarHit::Thumb` takes precedence over marks sitting behind the thumb so thumb dragging remains reachable.
   - Clicking an unmarked region of the scrollbar track preserves existing `TrackBefore` / `TrackAfter` page-up and page-down scrolling.
   - Respect alternate-screen isolation and VT mouse reporting precedence; clicks are ignored on the alternate screen or when no scrollbar is visible.

3. **Bidirectional failed-command navigation commands:**
   - Register two commands in `harbor-app`'s command registry ([registry.rs](../../crates/harbor-app/src/command/registry.rs)):
     - `shell.previous-failed-command` ("Previous failed command")
     - `shell.next-failed-command` ("Next failed command")
   - Both commands are `palette_visible = true`, have default chord `None` (unbound by default), and are user-bindable via `[keybindings]` ([ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md)).
   - Both use `AvailabilityPolicy::PrimaryScreen("Shell integration workflows are unavailable in the alternate screen")` (matching `shell.previous-prompt` / `shell.next-prompt` / `shell.copy-command-output`) and are gated behind `Confirmation Input Gate` ([ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md)) and exact live `SessionId` validation on `harbor-server`.
   - Share `focused_command_id` with `shell.previous-prompt`, `shell.next-prompt`, and scrollbar mark clicks so `shell.copy-command-output` and `shell.open-output-in-editor` target the navigated failed command.
   - *(Explicit assumption)* Failed-command navigation eligibility and clamping mirror `navigate_previous` / `navigate_next` in [command_tracker.rs](../../crates/harbor-terminal/src/command_tracker.rs):
     - Only `Finished(Some(code != 0))` records with a resolvable prompt anchor are eligible.
     - `shell.previous-failed-command` jumps to the latest earlier failed command when focused (or the latest failed command above the live cursor, falling back to the latest failed command overall, when unfocused), clamping at the oldest failed command without wrapping.
     - `shell.next-failed-command` jumps to the earliest later failed command when focused, clamping at the newest failed command without wrapping; it is a no-op when unfocused or when no failed commands exist.
   - Jumping to a failed command sets `suppress_scroll_snap(self.screen.view_offset() > 0)` just like `previous_prompt` and `next_prompt` in [lib.rs](../../crates/harbor-terminal/src/lib.rs).

4. **Client-server IPC v25 synchronization and detach/reattach preservation:**
   - Bump `harbor-ipc` `PROTOCOL_VERSION` from `24` to `25` ([lib.rs](../../crates/harbor-ipc/src/lib.rs), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
   - Carry bounded primary-buffer projected scrollbar command marks (at most `256` entries) in `TerminalProjectionDto` / `TerminalSnapshot` so the client `Scrollbar` renderer has authoritative mark positions and pass/fail classifications across snapshots, incremental updates, and detach/reattach.
   - Invalidate `ScrollbarUploadKey` in [scrollbar.rs](../../crates/harbor-terminal/src/render/scrollbar.rs) whenever projected marks or the active palette colors used for marks change.
   - Add `ClientMessage::PreviousFailedCommand { session_id }` and `ClientMessage::NextFailedCommand { session_id }` in [session.rs](../../crates/harbor-ipc/src/protocol/session.rs), rejecting stale/closed `SessionId`s with no state change.

5. **Bilingual documentation and verification gates:**
   - Update user-facing documentation in lockstep across English and Simplified Chinese ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)): `docs/app/commands.md`, `docs/terminal/vt.md`, and their `docs/zh-CN/` mirrors.
   - Satisfy Issue [#313](https://github.com/wangjq4214/harbor/issues/313) quality gates: `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, `python scripts/docs/check_docs.py` (via `pwsh -NoProfile -File scripts/dev/check_quick.ps1`), GPU tests with `HARBOR_TEST_GPU=dx12-warp`, and interactive Windows GUI/GPU verification evidence.

## Solution

Keep mark ownership, projection, geometry, hit testing, and rendering inside `harbor-terminal` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)):

- `CommandTracker` exports bounded (`<= 256`) primary-buffer pass/fail scrollbar mark projections (derived from `ContentAnchor` positions and `Finished(Some(0))` / `Finished(Some(code != 0))` status) and adds failed-only navigation methods mirroring `navigate_previous` / `navigate_next` while sharing `focused_command_id`.
- `TerminalSnapshot` and `TerminalProjectionDto` carry the projected marks over `harbor-ipc` (`PROTOCOL_VERSION` `24 -> 25`).
- `scrollbar_geometry` extends hit testing with a mark hit outcome resolved against thumb priority, fail-over-pass priority, and closest-Y tie-breaking, leaving `TrackBefore` / `TrackAfter` for unmarked track regions.
- `PointerInteraction` on `harbor-server` handles left-click hits on scrollbar marks by jumping to the target command anchor via `scroll_to_command_anchor`, updating `focused_command_id`, and triggering redraw/scroll-snap suppression.
- `render::scrollbar::Scrollbar` renders pass and fail mark quads on the track using `palette.normal[2]` and `palette.normal[1]` from `TerminalAppearance` (drawing fail marks above pass marks on overlap) and includes marks plus mark colors in `ScrollbarUploadKey`.
- `harbor-app` / `harbor-app-ui` register `shell.previous-failed-command` and `shell.next-failed-command` (`palette_visible = true`, default chord `None`, `AvailabilityPolicy::PrimaryScreen`), dispatching `ClientMessage::PreviousFailedCommand` / `NextFailedCommand` behind `Confirmation Input Gate`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Command registry & palette | `harbor-app` / `harbor-app-ui` → `harbor` client | `shell.previous-failed-command` / `shell.next-failed-command` invocation (Command Palette or `[keybindings]`) on primary screen with confirmation gate closed | Dispatches `PreviousFailedCommand` / `NextFailedCommand` intent targeting the active/focused pane or scratchpad session |
| Failed-command navigation IPC | `harbor` client → `harbor-server` → `harbor-terminal` (`harbor-ipc` v25) | Exact live `SessionId` on primary screen | Jumps to previous/next `Finished(Some(code != 0))` command anchor, updates `focused_command_id`, suppresses scroll snap when scrolled up, or no-ops for stale session / alt screen / no failures |
| Scrollbar mark projection & sync | `harbor-terminal` → `harbor-server` → `harbor-ipc` v25 → `harbor` renderer | Primary-buffer `CommandTracker` records (`<= 256`) reconciled after resize, eviction, clear, and `RIS` | Bounded pass/fail marks synced in `TerminalSnapshot` / `TerminalProjectionDto` across updates and detach/reattach, driving `ScrollbarUploadKey` invalidation |
| Scrollbar geometry & pointer hit testing | `harbor-terminal::scrollbar_geometry` & `pointer` (`harbor-server`) ↔ `harbor-terminal::render::scrollbar` (`harbor` client) | `ScrollbarMetrics`, `RenderViewport`, projected marks, and active `Palette` (`normal[2]` / `normal[1]`) | Consistent track coordinates for rendering (fail drawn over pass) and hit testing (thumb > fail mark > pass mark > unmarked track page scroll) |

## End-to-End Tests

### Pass and fail scrollbar marks track theme palette and primary-buffer lifecycle
- **Given:** A primary-screen session with scrollback (`scroll_count > 0`) containing `OSC 133` commands ending with exit code `0`, exit code `1`, no exit code (`Finished(None)`), and an active `Running` command.
- **When:** The session is rendered, the terminal `Palette` changes (changing `normal[2]` / `normal[1]`), the terminal resizes/reflows, oldest records evict past `256`, or `ClearScrollback` / `RIS` runs.
- **Then:** Only `Finished(Some(0))` and `Finished(Some(1))` produce marks colored with `palette.normal[2]` and `palette.normal[1]`; palette updates invalidate and redraw marks; resize/eviction update or prune mark positions cleanly; `ClearScrollback` and `RIS` clear stale marks.

### Non-OSC-133 shell, zero scrollback, and alternate screen remain unaffected
- **Given:** (a) An ordinary shell with scrollback and no `OSC 133` markers, (b) an `OSC 133` shell with `scroll_count == 0`, or (c) an alternate-screen application.
- **When:** The terminal renders and the user invokes `shell.previous-failed-command` or `shell.next-failed-command`.
- **Then:** No scrollbar marks are drawn, no terminal cell rows change, scrollbar clicks retain existing behavior (hidden in alt screen / zero scrollback), and failed-command commands pass through / remain unavailable on the alternate screen.

### Clicking scrollbar marks jumps and focuses with fail-priority overlap resolution
- **Given:** A primary-screen session with scrollback and both passing and failing `OSC 133` marks, including two marks (one pass, one fail) overlapping at the same track region, plus a visible thumb.
- **When:** The user left-clicks (a) an isolated pass mark, (b) the overlapping pass+fail region, (c) the thumb over a mark, and (d) an unmarked track region above/below the thumb.
- **Then:** Case (a) scrolls to and focuses the pass command; case (b) selects and focuses the fail command over the pass command; case (c) initiates thumb dragging without jumping; case (d) performs existing `TrackBefore` / `TrackAfter` page scrolling.

### Bidirectional failed-command navigation clamps and integrates with command-output workflows
- **Given:** A primary-screen session with `OSC 133` commands in order: pass, fail A, pass, fail B, pass.
- **When:** The user runs `shell.previous-failed-command` repeatedly, then `shell.next-failed-command` repeatedly, and then runs `shell.copy-command-output` or `shell.open-output-in-editor` while focused on fail A.
- **Then:** Navigation visits fail B then fail A and clamps at fail A; stepping forward visits fail B and clamps at fail B; `shell.copy-command-output` and `shell.open-output-in-editor` target fail A via the shared `focused_command_id`.

### Confirmation Input Gate, stale `SessionId`, and detach/reattach consistency
- **Given:** Either an active `In-Window Confirmation Overlay` (`Confirmation Input Gate`), a stale `SessionId` after closing a session, or a client detaching and reattaching to a live `harbor-server` session containing `OSC 133` pass/fail records and scrollback.
- **When:** Failed-command commands are dispatched or the client reattaches.
- **Then:** Modal and stale-session requests perform no jump or focus change; reattaching restores the full bounded set of scrollbar pass/fail marks immediately on the initial `WorkspaceSnapshot`.

### Floating Scratchpad support
- **Given:** A live `Floating Scratchpad Terminal` on the primary screen with scrollback and `OSC 133` pass/fail command records.
- **When:** The scratchpad is focused and scrolled, a scrollbar mark is clicked, or `shell.previous-failed-command` / `shell.next-failed-command` is invoked.
- **Then:** Pass/fail marks render on the scratchpad scrollbar and both click-to-jump and failed-command navigation work identically to regular panes.

## Decisions

- **Choice:** Register bidirectional commands `shell.previous-failed-command` and `shell.next-failed-command`, both `palette_visible = true`, default chord `None` (unbound by default), configurable via `[keybindings]`.
  - **Reason/source:** Confirmed by user (2026-12-26, A1); [ADR 0146](../adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md), [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md).
- **Choice:** Support left-clicking scrollbar marks to jump directly to and focus the target command (`focused_command_id`), prioritizing fail marks on overlap while preserving unmarked-track page-up/page-down scrolling.
  - **Reason/source:** Confirmed by user (2026-12-26, A2); [ADR 0146](../adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md).
- **Choice:** Reuse active `Terminal Theme` `Palette` ANSI green (`palette.normal[2]`) and ANSI red (`palette.normal[1]`) for pass/fail marks, with no new `config.toml` keys in v1.
  - **Reason/source:** Confirmed by user (2026-12-26, A3); [ADR 0146](../adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md), [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md).
- **Choice:** *(explicit assumption)* Emit marks only for `Finished(Some(0))` (pass) and `Finished(Some(code != 0))` (fail); omit `Prompting`, `Running`, and `Finished(None)`.
  - **Reason/source:** Matches the explicit pass/fail semantics of Issue [#313](https://github.com/wangjq4214/harbor/issues/313) without cluttering the scrollbar with ambiguous or in-flight markers.
- **Choice:** *(explicit assumption)* Share the scrollbar's visibility lifecycle (`scroll_count > 0 && !is_alt` with at least one mark) across both regular panes and the `Floating Scratchpad Terminal`.
  - **Reason/source:** Consistent with existing `Scrollbar` visibility in [scrollbar.rs](../../crates/harbor-terminal/src/render/scrollbar.rs) and scratchpad session reuse ([ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)).
- **Choice:** *(explicit assumption)* Failed-command navigation mirrors `navigate_previous` / `navigate_next` clamping (no wrap-around, no-op when unfocused on `next` or when no failed records exist) and shares `focused_command_id` with `PreviousPrompt`, `NextPrompt`, and mark clicks.
  - **Reason/source:** Aligns seamlessly with [command_tracker.rs](../../crates/harbor-terminal/src/command_tracker.rs) and existing `shell.copy-command-output` / `shell.open-output-in-editor` targeting.
- **Choice:** *(explicit assumption)* Draw fail marks above pass marks on visual overlap; within the same priority tier on click, choose closest Y (ties break to the most recent command); `ScrollbarHit::Thumb` takes precedence over marks behind the thumb.
  - **Reason/source:** Ensures failures remain visually and interactively discoverable without breaking thumb drag.

## Test Plan

- **Unit & integration tests:**
  - `harbor-terminal`:
    - `CommandTracker` mark projection (`Finished(Some(0))` / `Finished(Some(code != 0))` only, `<= 256` cap, eviction, `ClearScrollback`, `RIS`, resize/reflow reprojection, alt-screen isolation).
    - `CommandTracker` failed-only navigation (`previous_failed` / `next_failed`, unfocused fallback, clamping without wrap, shared `focused_command_id`, integration with `resolve_output_range`).
    - `scrollbar_geometry` mark rect computation, overlap draw ordering (fail above pass), click hit testing (thumb > fail > pass > closest-Y / latest-command tie-break > `TrackBefore` / `TrackAfter`).
    - `PointerInteraction` click-to-jump behavior (scrolls to anchor, updates `focused_command_id`, suppresses scroll snap, preserves thumb drag and unmarked page scroll, ignores alt screen / VT mouse mode).
    - `ScrollbarUploadKey` invalidation on mark changes and `Palette` `normal[2]`/`normal[1]` changes.
  - `harbor-ipc`: `PROTOCOL_VERSION == 25` checks and codec round-trip tests for projected scrollbar command marks in `TerminalProjectionDto` and `ClientMessage::PreviousFailedCommand` / `NextFailedCommand`.
  - `harbor-server`: live vs. stale `SessionId` gating, scratchpad dispatch, `TerminalProjectionDto` mark propagation, and detach/reattach `WorkspaceSnapshot` preservation.
  - `harbor-app` / `harbor-app-ui`: command registry presence for `shell.previous-failed-command` and `shell.next-failed-command`, `palette_visible = true`, default chord `None`, `AvailabilityPolicy::PrimaryScreen`, and `[keybindings]` override support.
- **GPU tests:**
  - `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1` covering scrollbar mark rendering, fail-over-pass layering, and palette update redraws.
- **Quality gates:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (runs `scripts/docs/check_docs.py` bilingual check)
- **Interactive Windows GUI/GPU verification:**
  - Real `pwsh` session with `OSC 133` producing long scrollback containing interleaved passing and failing commands: verify green/red marks appear on the scrollbar, update with terminal theme switches, remain visible after scrolling/resizing, and jump cleanly on click (including overlapping marks).
  - Verify `shell.previous-failed-command` and `shell.next-failed-command` via Command Palette and custom `[keybindings]`, followed by `shell.copy-command-output`.
  - Verify ordinary `cmd` without `OSC 133` and alternate-screen TUIs show no marks.

## Out of Scope

- Non-standard shell wrappers that break ordinary shells without `OSC 133`.
- New `config.toml` visibility toggles or custom scrollbar mark color keys in v1.
- Per-row terminal cell gutter indicators or viewport column changes.
- Hover tooltips or command/exit-code previews on scrollbar marks.
- Sibling Issue [#271](https://github.com/wangjq4214/harbor/issues/271) items: [#314](https://github.com/wangjq4214/harbor/issues/314) (sticky prompt header), [#315](https://github.com/wangjq4214/harbor/issues/315) (per-command execution duration), and [#316](https://github.com/wangjq4214/harbor/issues/316) (open output in external editor, specified in [Spec 0086](./0086-open-output-or-screen-in-external-editor.md)).

## Future Evolution

- Optional `config.toml` visibility toggle if users ask to hide scrollbar marks in `OSC 133`-enabled shells.
- Hover tooltips showing the command exit code or summary when hovering a scrollbar mark (note: may pair naturally with Issue [#315](https://github.com/wangjq4214/harbor/issues/315) execution duration once delivered).
