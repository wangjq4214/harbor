# OSC 133 Sticky Prompt Header

**Spec ID:** 0090
**Status:** Draft
**Date:** 2026-12-27
**Sources:** [Issue #314](https://github.com/wangjq4214/harbor/issues/314), [Issue #271](https://github.com/wangjq4214/harbor/issues/271), User clarification conversation (2026-12-27), [ADR 0147](../adr/0147-osc133-sticky-prompt-header.md), [ADR 0146](../adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md), [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)

## Requirements

1. **Terminal-layer sticky prompt header and theme fidelity:**
   - Render the sticky prompt header inside `harbor-terminal`'s `TerminalRenderPipeline` ([pipeline.rs](../../crates/harbor-terminal/src/render/pipeline.rs)) by pinning actual primary-buffer terminal cell rows at the top of the viewport without altering PTY grid `rows`/`cols` or triggering resize/reflow.
   - Preserve ANSI SGR colors, decorations, box drawing, terminal font metrics, Nerd Font icons, and emoji sequences on pinned rows.
   - *(Explicit assumption)* Back pinned rows with an opaque/high-contrast terminal surface derived from the active `Terminal Theme` `Palette` (`TerminalAppearance`) and separate them from underlying scrolled output with a subtle bottom separator line, keeping chrome `Application Appearance Mode` tokens independent ([ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md)).
   - Keep the scrollbar track unobstructed when visible so thumb dragging and #313 pass/fail command marks remain usable ([ADR 0146](../adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md)).
   - Share identical behavior across regular panes, split panes, and the `Floating Scratchpad Terminal` ([ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)).
   - Do not add `config.toml` toggles in v1 and do not rely on non-standard shell wrappers (ordinary shells without `OSC 133` must work cleanly).

2. **Scrollback-only activation, 2-row cap, short-viewport guard, and lifecycle:**
   - Display strictly on the primary buffer when scrolled up (`view_offset > 0 && !is_alt`) and the viewport top row (`view_start_generation()`) lies inside a tracked executed `OSC 133` command whose prompt row has scrolled above `view_start_generation()`.
   - Cap pinned content at `<= 2` physical rows (`MAX_STICKY_PROMPT_ROWS = 2`) to support multi-line prompts (e.g., Starship, Oh My Posh).
   - *(Explicit assumption)* Resolve the active command from `CommandTracker` ([command_tracker.rs](../../crates/harbor-terminal/src/command_tracker.rs)) records with `has_executed()` and a live resolvable prompt anchor where `prompt_start_gen < view_top_gen` and `view_top_gen <= output_end_gen` (using `live_cursor.generation` while `Running`). Extract rows from `prompt_start` (or `prompt_end` fallback) through the last command-input row before `output_start`, trimming any leading completely blank spacer row and taking up to the first `2` rows so multi-line prompts and command starts remain visible.
   - *(Explicit assumption)* Hide automatically when `snapshot.rows < 5` so at least `3` rows of scrolled output remain visible below a 2-row sticky header.
   - Hide on the alternate screen ([ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md)), when `view_offset == 0`, for ordinary shells without `OSC 133` markers, or when the command's prompt anchor is evicted from `NormalBuf` history or cleared via `ClearScrollback` / `RIS`; update cleanly on resize/reflow.

3. **Interactive click-to-jump and pointer/hover isolation:**
   - Left-clicking the rendered sticky prompt header jumps back to that command's prompt anchor (scrolling it into view and setting `suppress_scroll_snap(view_offset > 0)`), updates `focused_command_id` (sharing focus state with `shell.previous-prompt`, `shell.next-prompt`, `shell.previous-failed-command`, `shell.next-failed-command`, `shell.copy-command-output`, and `shell.open-output-in-editor` per [ADR 0146](../adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md)), and consumes the press without starting text selection or activating covered `OSC 8` / implicit hyperlinks.
   - *(Explicit assumption)* Hit-testing priority order is `VT mouse reporting > Scrollbar (Thumb > CommandMark > Track) > Sticky Prompt Header > Terminal cells (selection / hyperlinks)`.
   - *(Explicit assumption)* Mouse wheel events over the sticky prompt header continue scrolling the terminal normally.
   - *(Explicit assumption)* Client hover evaluation ([terminal_view.rs](../../crates/harbor-app/src/terminal_view.rs)) suppresses `OSC 8` and Ctrl+hover implicit-URL feedback on rows covered by the sticky prompt header and keeps the default arrow cursor per `Desktop Pointer Cursor Policy`.

4. **Client-server IPC v26 synchronization and detach/reattach preservation:**
   - Bump `harbor-ipc` `PROTOCOL_VERSION` from `25` to `26` ([lib.rs](../../crates/harbor-ipc/src/lib.rs), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
   - Carry an optional bounded sticky prompt header DTO (at most `2` rows of `CellDto`, bounded to `snapshot.cols`, plus row-origin and command identity metadata needed for rendering and hover suppression) on `TerminalProjectionDto` ([projection.rs](../../crates/harbor-ipc/src/protocol/projection.rs)) / `TerminalProjection` ([update.rs](../../crates/harbor-terminal/src/update.rs)) across full snapshots, incremental delta updates, and detach/reattach `WorkspaceSnapshot`.
   - Reject malformed or over-limit wire payloads (`rows > 2` or row cell count mismatch against `cols`) with `IpcError::Codec`.
   - Invalidate sticky header render state in `TerminalRenderPipeline` whenever the sticky header content/identity, viewport geometry, or active `Palette` changes.

5. **Bilingual documentation and verification gates:**
   - Update `docs/terminal/vt.md` and `docs/zh-CN/terminal/vt.md` in lockstep ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)).
   - Satisfy Issue [#314](https://github.com/wangjq4214/harbor/issues/314) quality gates: `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (runs `scripts/docs/check_docs.py`), GPU tests with `HARBOR_TEST_GPU=dx12-warp`, and interactive Windows GUI/GPU verification evidence.

## Solution

Keep resolution, projection, hit testing, and rendering inside `harbor-terminal` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)), synchronized cleanly over `harbor-ipc` v26:

- `CommandTracker` and `Screen::shell_integration` ([command_tracker.rs](../../crates/harbor-terminal/src/command_tracker.rs), [shell_integration.rs](../../crates/harbor-terminal/src/screen/shell_integration.rs)) resolve the active scrolled-past executed command when `view_offset > 0 && !is_alt && rows >= 5`, extracting up to `2` retained primary-buffer physical rows (trimming a leading completely blank spacer row) alongside command identity and prompt-anchor metadata.
- `TerminalProjection` ([update.rs](../../crates/harbor-terminal/src/update.rs)) and `TerminalProjectionDto` ([projection.rs](../../crates/harbor-ipc/src/protocol/projection.rs)) carry the optional bounded sticky prompt header over `harbor-ipc` (`PROTOCOL_VERSION` `25 -> 26`), validating `rows <= 2` and row width `== cols` on decode.
- `TerminalRenderPipeline` ([pipeline.rs](../../crates/harbor-terminal/src/render/pipeline.rs)) paints the sticky header overlay above scrolled terminal rows/images/highlights/selection/text/cursor and below the scrollbar, backed by an opaque/high-contrast `Terminal Theme` surface and bottom separator line, reusing terminal cell/font/Nerd Font/emoji rendering without changing PTY grid dimensions.
- `PointerInteraction` ([pointer.rs](../../crates/harbor-terminal/src/pointer.rs)) intercepts left-clicks inside the sticky header region (after VT mouse reporting and scrollbar checks) to call `focus_and_scroll_to_command` and suppress scroll snap when `view_offset > 0`, while leaving wheel scrolling untouched; client hover evaluation ([terminal_view.rs](../../crates/harbor-app/src/terminal_view.rs)) suppresses link hover feedback on rows covered by the sticky header.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Sticky prompt resolution | `CommandTracker` / `Screen` → `TerminalProjection` | Primary-buffer `OSC 133` records (`<= 256`), `view_offset`, `view_start_generation()`, `snapshot.rows`, `is_alt` | Optional bounded (`<= 2` rows) sticky prompt header payload with command identity, cells, and geometry invariants, or `None` when hidden/ineligible |
| Sticky prompt wire sync | `harbor-server` → `harbor-ipc` v26 → `harbor` client | Optional sticky header DTO (`<= 2` rows of `cols` `CellDto`s + metadata) on `TerminalProjectionDto` | Validated header across full snapshots, incremental deltas, and detach/reattach `WorkspaceSnapshot`; rejects `rows > 2` or width mismatch with `IpcError::Codec` |
| Terminal-layer sticky rendering | `TerminalProjection` → `TerminalRenderPipeline` | Pinned cell rows, active `Terminal Theme` `Palette`, `RenderViewport`, `blink_visible` / focus state | Top-pinned ANSI/font/Nerd Font/emoji overlay with opaque backing + bottom separator below the scrollbar, invalidated on content/palette/viewport changes without altering PTY `rows`/`cols` |
| Pointer hit testing & hover isolation | `harbor-terminal::pointer` & `harbor-app::terminal_view` | `ScrollbarMetrics`, sticky header row count, `RenderViewport`, pointer position & modifiers | `VT mouse > Scrollbar > Sticky Header > Cells` priority; header click jumps to prompt anchor & updates `focused_command_id` (suppressing scroll snap); wheel scrolls normally; client hover suppresses covered links |

## End-to-End Tests

### Scrollback activation, multi-line ANSI fidelity, and theme palette updates
- **Given:** A primary-screen session with a multi-line (`2`-row) ANSI-styled `OSC 133` prompt (including colored segments, Nerd Font icon, or emoji) followed by long output scrolled so `view_offset > 0` and the prompt sits above `view_start_generation()`.
- **When:** The terminal renders and the user later switches the active `Terminal Theme` `Palette`.
- **Then:** Both prompt rows remain pinned at the top of the viewport with original ANSI colors, font, icon/emoji styling, an opaque backing, and a bottom separator line without changing PTY `rows`/`cols`; switching `Terminal Theme` updates the header surface and colors immediately without affecting chrome `Application Appearance Mode` tokens.

### Live tail, short viewport, non-OSC-133 shell, and alternate-screen hiding
- **Given:** (a) An `OSC 133` command at live bottom (`view_offset == 0`), (b) a scrolled-up `OSC 133` session resized to `rows < 5`, (c) an ordinary shell with scrollback and no `OSC 133` markers, or (d) an alternate-screen application.
- **When:** The terminal renders and receives pointer clicks on the top rows.
- **Then:** No sticky prompt header is rendered in any case (a)–(d), terminal rows render unmodified, and pointer interactions pass directly to normal terminal selection/hyperlinks/VT reporting.

### Click-to-jump, shared focus integration, and covered-content suppression
- **Given:** A scrolled-up primary-screen session showing a sticky prompt header over output cells containing text and an `OSC 8` or implicit `http://` hyperlink.
- **When:** The user hovers (including Ctrl+hover) over the sticky header and then left-clicks it, followed by invoking `shell.copy-command-output` or `shell.open-output-in-editor`.
- **Then:** Hover shows the default arrow cursor with no underline/pointer feedback for the covered link; left-clicking jumps to the pinned command's prompt anchor (suppressing scroll snap when `view_offset > 0`), updates `focused_command_id`, starts no selection, and activates no covered link; `shell.copy-command-output` and `shell.open-output-in-editor` target that command.

### Scrollbar precedence and wheel scrolling over header
- **Given:** A scrolled-up primary-screen session with both a sticky prompt header and a visible scrollbar containing a thumb and #313 pass/fail command marks.
- **When:** The user clicks the scrollbar thumb or a mark aligned vertically with the sticky header rows, and scrolls the mouse wheel while hovering over the sticky header.
- **Then:** Scrollbar clicks hit `Thumb` / `CommandMark` / track instead of jumping via the sticky header; wheel events scroll the viewport normally (and hide the header once scrolled back to the prompt or `view_offset == 0`).

### Resize/reflow reprojection, eviction, ClearScrollback, and RIS cleanup
- **Given:** A scrolled-up primary-screen session displaying a sticky prompt header.
- **When:** The terminal resizes/reflows, oldest scrollback rows evict the prompt anchor, or `ClearScrollback` / `RIS` runs.
- **Then:** Resize/reflow updates pinned rows cleanly (never exceeding `2` rows and hiding if `rows < 5`); evicting the prompt anchor, `ClearScrollback`, or `RIS` clears the sticky header with no stale rows or dangling command target.

### Client-server IPC v26 detach/reattach and Floating Scratchpad support
- **Given:** A live `harbor-server` regular pane or `Floating Scratchpad Terminal` scrolled deep inside a tracked `OSC 133` command's output.
- **When:** A client detaches and reattaches, or receives incremental updates while scrolling through command boundaries.
- **Then:** The sticky prompt header restores immediately on `WorkspaceSnapshot` and updates across incremental deltas in both regular panes and the scratchpad; malformed wire payloads (`rows > 2` or width mismatch) are rejected with `IpcError::Codec`.

## Decisions

- **Choice:** Render the sticky prompt header in `harbor-terminal`'s `TerminalRenderPipeline` by pinning actual primary-buffer terminal cell rows using the active `Terminal Theme` `Palette`, without changing PTY grid dimensions, and sharing behavior across regular panes, split panes, and `Floating Scratchpad Terminal`.
  - **Reason/source:** Confirmed by user (2026-12-27, A1); [ADR 0147](../adr/0147-osc133-sticky-prompt-header.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md).
- **Choice:** Show strictly on the primary buffer when scrolled up (`view_offset > 0 && !is_alt`) inside a tracked `OSC 133` command's output, capped at `<= 2` rows and auto-hidden on short viewports.
  - **Reason/source:** Confirmed by user (2026-12-27, A2); [ADR 0147](../adr/0147-osc133-sticky-prompt-header.md), [ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md).
- **Choice:** Left-clicking the sticky header jumps back to the command's prompt anchor and updates `focused_command_id` (consistent with #313 scrollbar marks), with no new `config.toml` toggle in v1 and no non-standard shell wrappers.
  - **Reason/source:** Confirmed by user (2026-12-27, A3); [ADR 0147](../adr/0147-osc133-sticky-prompt-header.md), [ADR 0146](../adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md).
- **Choice:** Bump `harbor-ipc` `PROTOCOL_VERSION` from `25` to `26` to carry optional bounded (`<= 2` rows) sticky prompt header data on `TerminalProjectionDto` / `TerminalProjection`.
  - **Reason/source:** [ADR 0147](../adr/0147-osc133-sticky-prompt-header.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md).
- **Choice:** *(explicit assumption)* Resolve the active command from `CommandTracker` records with `has_executed()` and a live prompt anchor (`prompt_start_gen < view_top_gen <= output_end_gen`, using `live_cursor.generation` while `Running`), trimming any leading completely blank spacer row and taking up to the first `2` rows from prompt start through the last command-input row before `output_start`.
  - **Reason/source:** Keeps multi-line prompts (Starship / Oh My Posh) and command starts visible without surfacing meaningless leading blank rows.
- **Choice:** *(explicit assumption)* Hide automatically when `snapshot.rows < 5`.
  - **Reason/source:** Preserves at least `3` visible rows of scrolled output below a 2-row sticky header.
- **Choice:** *(explicit assumption)* Enforce `VT mouse reporting > Scrollbar (Thumb > CommandMark > Track) > Sticky Prompt Header > Terminal cells` hit-testing priority, pass wheel events through to scroll normally, and suppress client link-hover feedback/cursors on rows covered by the sticky header.
  - **Reason/source:** Prevents sticky header clicks from breaking scrollbar drag/#313 marks or activating hidden hyperlinks behind the header, matching `Desktop Pointer Cursor Policy`.
- **Choice:** *(explicit assumption)* Paint pinned rows over an opaque/high-contrast `Terminal Theme` backing with a subtle bottom separator line, keeping the scrollbar unobstructed.
  - **Reason/source:** Guarantees legibility over arbitrary scrolled command output while preserving [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md) theme separation.

## Test Plan

- **Unit & integration tests:**
  - `harbor-terminal`:
    - `CommandTracker` / `Screen` sticky prompt resolution (`view_offset == 0`, `is_alt`, `rows < 5`, non-OSC-133, single-line vs. 2-row vs. 3+-row truncation, leading blank spacer row trim, `Running` vs. `Finished`, prompt-anchor eviction, `ClearScrollback`, `RIS`, resize/reflow reprojection).
    - `PointerInteraction` hit-testing priority (`VT mouse > Scrollbar > Sticky Header > Cells`), click-to-jump with `focused_command_id` update and `suppress_scroll_snap`, selection/hyperlink suppression under header, and wheel pass-through.
    - Layout/overlay bounds ensuring pinned header never overlaps the visible scrollbar track and preserves cell coordinates without changing PTY `rows`/`cols`.
  - `harbor-ipc`: `PROTOCOL_VERSION == 26` checks, codec round-trip tests for `TerminalProjectionDto` sticky header payloads (`None`, 1 row, 2 rows), and rejection of `rows > 2` or width mismatch (`IpcError::Codec`).
  - `harbor-server`: propagation of sticky prompt header in snapshots and incremental deltas, detach/reattach `WorkspaceSnapshot` preservation, and `Floating Scratchpad Terminal` support.
  - `harbor-app`: hover suppression for `OSC 8` and Ctrl+hover implicit URLs on rows covered by the sticky header.
- **GPU tests:**
  - `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1` covering sticky header opaque backing, bottom separator, ANSI/font/icon fidelity, scrollbar layering, and `Terminal Theme` palette updates.
- **Quality gates:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (runs `scripts/docs/check_docs.py`)
- **Interactive Windows GUI/GPU verification:**
  - Real `pwsh` session with `OSC 133` (including multi-line prompt such as Starship/Oh My Posh or ANSI-colored 2-line prompt) scrolled deep inside long output: verify pinned header appears on scroll-up, disappears at `view_offset == 0` and on short windows, stays legible over colored output, updates on terminal theme switches, keeps Nerd Font/emoji intact, jumps back and focuses command on click (followed by `shell.copy-command-output`), and respects scrollbar marks/thumb.
  - Verify ordinary `cmd` without `OSC 133` and alternate-screen TUIs show no sticky header.

## Out of Scope

- Non-standard shell wrappers that break ordinary shells without `OSC 133`.
- Pinning the sticky header during live bottom-of-buffer output (`view_offset == 0`).
- New `config.toml` visibility toggles or custom sticky-header color keys in v1.
- Widget-layer floating glass/chrome header bars inside `harbor-app-ui`.
- Sibling Issue [#271](https://github.com/wangjq4214/harbor/issues/271) items: [#313](https://github.com/wangjq4214/harbor/issues/313) (scrollbar pass/fail marks, recorded in [ADR 0146](../adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md)), [#315](https://github.com/wangjq4214/harbor/issues/315) (per-command execution duration), and [#316](https://github.com/wangjq4214/harbor/issues/316) (open output in external editor, recorded in [ADR 0144](../adr/0144-external-editor-output-inspection-and-snapshot-policy.md)).

## Future Evolution

- Optional `config.toml` toggle to disable the sticky prompt header or enable live-tail (`view_offset == 0`) pinning if requested by users.
- Pairing the sticky prompt header with execution duration metadata once Issue [#315](https://github.com/wangjq4214/harbor/issues/315) is delivered.
