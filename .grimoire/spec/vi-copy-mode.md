# Vi / Copy Mode (Keyboard-Driven Scrollback Navigation & Selection)

**Updated:** 2026-12-31
**Sources:** [Issue #318](https://github.com/wangjq4214/harbor/issues/318) (Parent: [Issue #269](https://github.com/wangjq4214/harbor/issues/269)), User clarification conversation (2026-12-31, A1–A3), [terminal.rs](../../crates/harbor-terminal/src/terminal.rs), [selection_model.rs](../../crates/harbor-terminal/src/selection_model.rs), [model.rs](../../crates/harbor-terminal/src/model.rs), [cursor.rs](../../crates/harbor-terminal/src/render/cursor.rs), [registry.rs](../../crates/harbor-app/src/command/registry.rs), [popups.rs](../../crates/harbor-app/src/overlay/popups.rs), [quick_select.rs](../../crates/harbor-app/src/overlay/quick_select.rs), [lib.rs](../../crates/harbor-ipc/src/lib.rs), [session.rs](../../crates/harbor-ipc/src/protocol/session.rs), [projection.rs](../../crates/harbor-ipc/src/protocol/projection.rs)
**ADRs:** [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0044](../adr/0044-unicode-text-unit-and-presentation-width-policy.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0064](../adr/0064-widget-and-application-component-ownership.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0077](../adr/0077-extensible-exclusive-application-popups.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md), [ADR 0145](../adr/0145-configurable-terminal-cursor-style-and-decscusr-baseline.md)

## Requirements

1. **Entry trigger, primary-screen exclusivity, and zero inactive interference:**
   - Expose a palette-visible command (e.g., `terminal.vi-copy-mode`, `"Enter Vi / Copy mode"`) in [registry.rs](../../crates/harbor-app/src/command/registry.rs) with default shortcut `Ctrl+Shift+X` and `AvailabilityPolicy::PrimaryScreen(...)` ([ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md)).
   - Disable Vi / Copy mode in the alternate screen so it never conflicts with full-screen TUI applications (`vim`, `less`, `tmux`, etc.); if an active Copy-mode session transitions into the alternate screen, exit Copy mode cleanly.
   - Target the currently focused terminal session (active workspace pane, or expanded `Floating Scratchpad Terminal` when focused per [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)).
   - Guarantee zero modal keybinding interference with normal terminal input when Vi / Copy mode is inactive; while active, consume handled and unhandled modal keys without leaking keystrokes to the PTY or triggering Broadcast Input.

2. **Server-authoritative Vi cursor, scrollback navigation, and motions in `harbor-terminal`:**
   - Keep all Vi / Copy mode cursor state, motion math, visual selection anchor/mode tracking, and text extraction GPU-independent inside `harbor-terminal` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)), owned by `harbor-server` so motions traverse the complete primary scrollback history ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
   - *(Explicit assumption)* Entering Copy mode places the Vi cursor at the live terminal cursor's visible row/column (or the visible viewport's bottom-most line when scrolled up into history), clears any prior stale mouse selection, and suspends automatic snap-to-bottom on incoming PTY output so the user's review position stays anchored in generation space.
   - Support the standard Vi Copy motion suite with wide-character lead-cell normalization ([ADR 0044](../adr/0044-unicode-text-unit-and-presentation-width-policy.md)) and automatic viewport scrolling whenever the Vi cursor moves outside the visible rows:
     - **Basic directional motions:** `h`/`j`/`k`/`l` and `ArrowLeft`/`ArrowDown`/`ArrowUp`/`ArrowRight` (clamped to row/scrollback bounds).
     - **Line motions:** `0` (column 0 of current row), `^` (first non-whitespace cell of current row, or column 0 if blank), `$` (last non-empty cell of current row, or column 0 if blank), `Home`/`End` matching `0`/`$`.
     - **Word & WORD motions:** `w` / `b` / `e` (alphanumeric/underscore word vs. punctuation vs. whitespace boundaries) and `W` / `B` / `E` (whitespace-delimited non-blank `WORD` boundaries), crossing row boundaries across scrollback.
     - **Viewport jumps:** `H` (top visible row), `M` (middle visible row), `L` (bottom visible row).
     - **Scrollback & page motions:** `gg` (oldest retained scrollback row, or `[count]gg` 1-indexed line jump), `G` (bottom live row, or `[count]G` 1-indexed line jump), `Ctrl+U` / `Ctrl+D` (half-page up/down), `Ctrl+B` / `Ctrl+F` and `PageUp` / `PageDown` (full-page up/down).
     - **Numeric count prefix:** Digits `1`–`9` start a pending repeat count (followed by `0`–`9`, clamped to a bounded maximum such as `99_999`) applied to repeatable motions (`5j`, `3w`, `2Ctrl+D`, `10G`, etc.); `0` with no active count executes the line-start motion.

3. **Visual selection modes, endpoint swap, yank, and exit semantics:**
   - Support three visual selection sub-modes toggled from Copy (Normal) mode or switched directly between one another without leaving Copy mode:
     - `v`: Character-wise `Linear` selection (`SelectionMode::Linear`) anchored at the current Vi cursor.
     - `V`: Line-wise selection spanning full physical/logical lines from the anchor row through the cursor row (inclusive of full row width).
     - `Ctrl+V`: Rectangular block selection (`SelectionMode::Block`), reusing the rectangular geometry, highlight rendering, and physical-row `\n`-joined copy extraction established in [rectangular-block-selection.md](./rectangular-block-selection.md).
     - Pressing the currently active visual mode key again (`v` in Visual, `V` in Visual-Line, `Ctrl+V` in Visual-Block) clears the visual selection and returns to Copy (Normal) mode.
   - `o`: When a visual selection is active, swaps the selection anchor and the Vi cursor position (updating viewport visibility if the new cursor is off-screen).
   - `y` / `Enter`: Copies the active selection to the system clipboard and exits Copy mode cleanly.
     - *(Explicit assumption)* When no visual selection is active, `y` copies the single cell/grapheme under the Vi cursor (or `yy` copies the current line) — implement `yy` to yank the current line and exit Copy mode, while single `y` without selection awaits the second `y` (cancelled by any other key or `Esc`), and `Enter` without selection exits Copy mode without overwriting the clipboard.
   - `Esc`: If a visual selection or pending prefix (`g`, numeric count, `y`) is active, clears it and stays in Copy (Normal) mode; otherwise exits Copy mode.
   - `q` / `Ctrl+C`: Exits Copy mode immediately, clearing any transient visual selection.

4. **Scrollback stability, resize/eviction handling, and modal lifecycle:**
   - Track Vi cursor and visual anchor in scrollback generation coordinates (`GenPos` / `ContentAnchor` compatible per [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md)); if scrollback eviction removes the generation under the cursor or anchor, clamp to the oldest retained generation cleanly without panicking.
   - *(Explicit assumption)* On primary-buffer resize/reflow, clamp or exit cleanly if projection becomes invalid (exiting Copy mode on resize/tab-switch/pane-switch/session-close/scratchpad-collapse keeps coordinates deterministic and matches Quick Select's safety model).
   - *(Explicit assumption)* Participate in `PopupSlot` under `FocusScope::modal(true)` ([ADR 0077](../adr/0077-extensible-exclusive-application-popups.md)), remaining mutually exclusive with Search, Command Palette, Quick Select, Confirmation, and other popups; exiting Copy mode restores focus to the target terminal pane.

5. **Visual presentation (reverse-video block cursor, mode color & minimalist status pill) and IPC:**
   - Render active solid `CursorShape::Block` cursors using **reverse-video compositing** globally across `harbor-terminal::render` ([pipeline.rs](../../crates/harbor-terminal/src/render/pipeline.rs), [cursor.rs](../../crates/harbor-terminal/src/render/cursor.rs), `text.rs`, `box_drawing.rs`, `decoration.rs`): draw the solid block cursor **below** text, box-drawing, and decoration passes and automatically override the covered cell's foreground ink with a high-contrast dark/light color computed against the cursor fill color (keeping `Bar`, `Underline`, and `Hollow` cursors drawn above text), resolving glyph occlusion for both ordinary terminal block cursors and Vi / Copy mode.
   - Render the Vi cursor distinctly as a steady block cursor (independent of shell cursor blink/DECSCUSR state per [ADR 0145](../adr/0145-configurable-terminal-cursor-style-and-decscusr-baseline.md)) spanning 2 cells on wide CJK/emoji glyphs ([ADR 0044](../adr/0044-unicode-text-unit-and-presentation-width-policy.md)), colored to match the bottom-right status pill: `palette.normal[3]` for `COPY`, `palette.normal[6]` for `VISUAL` / `V-LINE`, and `palette.normal[5]` for `V-BLOCK`.
   - Render a minimalist typographic glass status pill in the bottom-right corner (`harbor-app-ui` `view!` composition per [ADR 0064](../adr/0064-widget-and-application-component-ownership.md) and [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)) showing the active sub-mode (`COPY`, `VISUAL`, `V-LINE`, `V-BLOCK`), any pending count/operator prefix (e.g., `5`, `g`), and concise key hints without gray keycap boxes or borders.
   - Extend `harbor-ipc` (`PROTOCOL_VERSION` `30` → `31` per [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)) to send typed Vi / Copy mode actions from client to `harbor-server` and project active Copy-mode state (active flag, visual sub-mode, Vi cursor viewport coordinates, and pending prefix/selection) back in `TerminalProjectionDto`.
   - Zero-config built-in defaults (no new `config.toml` section; users can rebind `terminal.vi-copy-mode` via existing `[keybindings.*]`).

6. **Bilingual documentation and verification gates:**
   - Update English and Simplified Chinese user documentation in lockstep ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)) documenting Vi / Copy mode shortcuts, motions, visual selection modes, and yank behavior.
   - Satisfy [Issue #318](https://github.com/wangjq4214/harbor/issues/318) quality gates: `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (including `check_docs.py` and `check_layout.py`), and interactive Windows GUI/GPU verification evidence when applicable.

## Solution

Keep Vi / Copy mode state, motion resolution, visual selection geometry, and yank text extraction GPU-independent inside `harbor-terminal` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)), driven by `harbor-server` over versioned `harbor-ipc` (`PROTOCOL_VERSION` `31`, [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)) and presented on the client through `PopupSlot` + `harbor-app-ui` + `harbor-terminal::render`:

- **Core Vi / Copy state machine (`harbor-terminal`):** Add a pure `CopyModeState` module on `Terminal` storing cursor `GenPos`, optional visual anchor + sub-mode (`Character`, `Line`, `Block`), pending numeric count, and pending multi-key operator (`g`, `y`). Motions query `Screen` scrollback/live lines directly, normalize wide-character continuation cells, clamp to retained generations, adjust `view_offset` to keep the Vi cursor visible, and emit `SelectionBounds` (`Linear` / `Block`) for rendering and `logical_content::selected_text` for yanking.
- **IPC contract (`harbor-ipc`, `PROTOCOL_VERSION` 30 → 31):** Add typed `CopyModeActionDto` (enter, exit, key/motion dispatch) on `ClientMessage` / `SessionActionDto` and carry projected `CopyModeProjectionDto` (sub-mode, visible Vi cursor `(col, row)`, pending prefix) in `TerminalProjectionDto`. Server yank emits the existing `HostEffectDto::CopyToClipboard`.
- **Modal key router & lifecycle (`harbor-app` & `src/remote_session/`):** Register `terminal.vi-copy-mode` (`Ctrl+Shift+X`, `AvailabilityPolicy::PrimaryScreen`) in [registry.rs](../../crates/harbor-app/src/command/registry.rs). Add a `CopyModeOverlayState` popup in `PopupSlot` under `FocusScope::modal(true)` ([ADR 0077](../adr/0077-extensible-exclusive-application-popups.md)) that translates modal key events (`hjkl`, arrows, `w/b/e/W/B/E`, `0/^/$`, `H/M/L`, `gg/G`, `Ctrl+U/D/B/F`, `PageUp/Down`, `Home/End`, digits, `v/V/Ctrl+V/o/y/Enter/Esc/q/Ctrl+C`) into IPC actions without leaking to the PTY, and automatically exits on alt-screen entry, pane/tab switch, resize, or session close/collapse.
- **In-grid cursor & status pill (`harbor-terminal::render` & `harbor-app-ui`):** Split cursor draw ordering in [pipeline.rs](../../crates/harbor-terminal/src/render/pipeline.rs) and [cursor.rs](../../crates/harbor-terminal/src/render/cursor.rs) so active solid `CursorShape::Block` cursors render **below** text/box-drawing/decoration passes with automatic high-contrast foreground ink override on the covered cell(s) (while `Bar`, `Underline`, and `Hollow` stay drawn above text). While Copy mode is active, override the steady block cursor color to match the active sub-mode (`palette.normal[3]` for `COPY`, `palette.normal[6]` for `VISUAL`/`V-LINE`, `palette.normal[5]` for `V-BLOCK`) and respect 2-cell wide glyphs, alongside the minimalist typographic glass status pill in `harbor-app-ui` via `view!`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Modal key capture to IPC | `harbor-app` (`CopyModeOverlayState` in `PopupSlot`) → `src/remote_session/` → `harbor-ipc` | Focused primary-screen `SessionId`, modal key events under `FocusScope::modal(true)` | Typed `CopyModeActionDto` frames with zero PTY/Broadcast leakage and automatic exit on focus/layout/alt-screen change |
| Server session to Vi engine | `harbor-server` → `harbor-terminal::Terminal` (`CopyModeState`) | `CopyModeActionDto`, retained primary `Screen` scrollback | Updated Vi cursor `GenPos`, viewport `view_offset`, `SelectionBounds` (`Linear`/`Block`), and yanked text (`HostEffectDto::CopyToClipboard`) |
| Projection to client rendering | `harbor-ipc` (`PROTOCOL_VERSION` 31 `TerminalProjectionDto`) → `harbor-terminal::render` & `harbor-app-ui` | Projected `CopyModeProjectionDto` and `SelectionBounds` | Steady Vi block cursor in grid, exact linear/line/block selection highlight, and bottom-right minimalist typographic status pill |

## End-to-End Tests

### Entry, primary-screen guard, and zero inactive interference
- **Given:** A focused terminal pane in primary screen, and a second pane running a full-screen TUI in alternate screen.
- **When:** (a) The user types `hjklvyoq` while Copy mode is inactive; (b) the user presses `Ctrl+Shift+X` in the alternate-screen pane; (c) the user presses `Ctrl+Shift+X` in the primary-screen pane (or invokes `"Enter Vi / Copy mode"` from Command Palette).
- **Then:** Case (a) sends all characters directly to the PTY with zero interception; case (b) does not enter Copy mode (command unavailable in alternate screen); case (c) enters Copy mode, displays the steady Vi block cursor and `COPY` status pill, and suppresses PTY input and Broadcast Input while active.

### Scrollback motions, word/WORD jumps, and numeric count prefixes
- **Given:** A primary-screen terminal with >200 lines of scrollback containing words, punctuation (`foo-bar::baz`), leading indentation, and wide CJK/emoji characters.
- **When:** In Copy mode, the user executes `10k`, `0`, `^`, `$`, `3w`, `b`, `e`, `W`, `B`, `E`, `H`, `M`, `L`, `Ctrl+U`, `Ctrl+D`, `Ctrl+B`, `Ctrl+F`, `gg`, and `G`.
- **Then:** The Vi cursor lands on exact expected cell coordinates (snapping cleanly to wide-character lead cells), scrolls the viewport automatically to keep the cursor visible, and stays anchored against incoming PTY output.

### Character, line, and block visual selections with endpoint swap and yank
- **Given:** Copy mode is active over a multi-line table with aligned columns and soft-wrapped lines.
- **When:** The user selects text using (a) `v` + motions + `o` + motion + `y`, (b) `V` + `2j` + `Enter`, and (c) `Ctrl+V` + `3j4l` + `y`.
- **Then:** Case (a) swaps anchor/cursor cleanly on `o`, highlights linear range, copies exact linear text, and exits Copy mode; case (b) selects full lines across 3 rows, copies them, and exits Copy mode; case (c) highlights the rectangular block via `SelectionMode::Block`, copies `\n`-joined column slices with trailing spaces trimmed per row, and exits Copy mode.

### Esc / q / Ctrl+C dismissal, yy line yank, and lifecycle auto-exit
- **Given:** Copy mode is active with a visual selection or pending `5` / `g` prefix.
- **When:** (a) The user presses `Esc` once, then `Esc` again; (b) the user presses `yy` in Copy (Normal) mode; (c) the user presses `q` or `Ctrl+C` while in Visual mode; (d) the child program enters alternate screen or the user switches tabs/panes.
- **Then:** Case (a) first clears the visual selection/prefix (staying in `COPY` mode) and exits Copy mode on the second `Esc`; case (b) copies the current line and exits Copy mode; case (c) exits Copy mode immediately without copying; case (d) exits Copy mode cleanly and restores normal focus without leaking keys.

## Decisions

- **Choice:** Use `Ctrl+Shift+X` as the default shortcut and restrict Vi / Copy mode to the **primary screen only** (`AvailabilityPolicy::PrimaryScreen`), auto-exiting if the session enters the alternate screen.
  - **Reason/source:** Confirmed by user (2026-12-31, A1) to avoid confusion with `vim`, `less`, and other alternate-screen TUI applications; [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md).
- **Choice:** Ship the standard Vi Copy suite in v1: `hjkl`/arrows, `w/b/e/W/B/E`, `0/^/$`/`Home`/`End`, `H/M/L`, `gg/G`, `Ctrl+U/D/B/F`/`PageUp`/`PageDown`, numeric count prefixes, `v`/`V`/`Ctrl+V` visual selection modes (reusing `SelectionMode::Block` from `#320`), `o` anchor/cursor swap, `y`/`Enter` yank-and-exit, `Esc` two-step cancel, and `q`/`Ctrl+C` immediate exit.
  - **Reason/source:** Confirmed by user (2026-12-31, A2); reuses `SelectionMode::Block` and [ADR 0044](../adr/0044-unicode-text-unit-and-presentation-width-policy.md).
- **Choice:** Deliver requirements as a living spec at `.grimoire/spec/vi-copy-mode.md` before implementation, keeping core Vi state GPU-independent in `harbor-terminal` on `harbor-server` and extending `harbor-ipc` (`PROTOCOL_VERSION` `30` → `31`).
  - **Reason/source:** Confirmed by user (2026-12-31, A3); [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md).
- **Choice:** Render active solid `CursorShape::Block` cursors in **reverse-video** globally (solid block below text/box-drawing/decoration with automatic high-contrast dark/light foreground ink override on the covered cell(s), keeping `Bar`, `Underline`, and `Hollow` above text).
  - **Reason/source:** Confirmed by user (2026-12-31, A1) to fix character occlusion under both ordinary terminal block cursors and Vi / Copy mode.
- **Choice:** Color the Vi / Copy mode block cursor by sub-mode to match the bottom-right status pill (`palette.normal[3]` for `COPY`, `palette.normal[6]` for `VISUAL` / `V-LINE`, `palette.normal[5]` for `V-BLOCK`), with automatic high-contrast foreground ink computed against that cursor color.
  - **Reason/source:** Confirmed by user (2026-12-31, A2).
- **Choice:** *(Explicit assumption)* Entering Copy mode starts the Vi cursor at the live cursor (or bottom visible line if scrolled up), freezes scroll snap on incoming PTY output, uses `yy` to yank the current line when no visual selection is active (`Enter` without selection exits without overwriting clipboard), participates in `PopupSlot` under `FocusScope::modal(true)`, and exits cleanly on pane/tab switch, resize, or session close/collapse.
  - **Reason/source:** Matches standard terminal Copy-mode ergonomics and aligns with `PopupSlot` exclusivity ([ADR 0077](../adr/0077-extensible-exclusive-application-popups.md)) and Quick Select (`#317`) safety invariants.

## Test Plan

- **Unit tests (`harbor-terminal`):**
  - Selection anchor/geometry tests: `v` linear, `V` line-wise, `Ctrl+V` block selection (4-direction normalization, `o` endpoint swap, `yy` line yank, wide CJK/emoji lead-cell clamping, soft-wrapped line handling).
  - Motion tests: `hjkl`/arrows, `0`/`^`/`$`, `w`/`b`/`e`/`W`/`B`/`E` across row boundaries and Unicode/punctuation, `H`/`M`/`L`, `gg`/`G` and `[count]G`, `Ctrl+U`/`D`/`B`/`F`, numeric count prefix accumulation/clamping/cancellation, viewport auto-scroll, scrollback eviction clamping, and alt-screen auto-exit.
- **Unit tests (`harbor-app` & `harbor-ipc`):**
  - Command registry & keybinding tests for `terminal.vi-copy-mode` (`Ctrl+Shift+X`, primary-screen availability, rebindable via `[keybindings.*]`).
  - Modal key-routing tests: all Vi keys routed cleanly while active, `Esc` two-step cancel, `q`/`Ctrl+C` immediate exit, `PopupSlot` mutual exclusion, and zero interference when inactive.
  - `harbor-ipc` codec round-trip tests for `CopyModeActionDto`, `CopyModeProjectionDto`, and `PROTOCOL_VERSION` (`31`).
- **Quality gates:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
- **Unit / GPU tests (`harbor-terminal::render`):**
  - Reverse-video solid `Block` cursor compositing: block quad drawn below text/box-drawing/decoration passes, automatic high-contrast foreground ink override on covered cells (normal terminal block cursor, 2-cell wide CJK/emoji glyph span, and Vi / Copy mode accent colors `normal[3]` / `normal[6]` / `normal[5]`), leaving `Bar`, `Underline`, and `Hollow` cursor rendering above text unaffected.
- **Manual / GPU verification:**
  - Interactive Windows GUI/GPU check verifying steady Vi block cursor rendering (including 2-cell CJK/emoji), linear/line/block highlights, status pill rendering, scrollback navigation, and clipboard yank across regular panes, split panes, and the floating scratchpad.

## Out of Scope

- Alternate-screen Vi / Copy mode (explicitly disabled in v1 per A1).
- In-mode incremental search (`/`, `?`, `n`, `N`) and inline character find (`f`, `F`, `t`, `T`, `;`, `,`).
- Custom Vi key remapping or `[copy_mode]` configuration tables in `config.toml` (only the entry command `terminal.vi-copy-mode` is rebindable via existing `[keybindings.*]`).
- Vi text objects (`iw`, `aw`, `i"`, etc.) and marks (`m`, `'`).

## Future Evolution

- Add inline character search (`f`/`F`/`t`/`T`/`;`/`,`) and in-mode scrollback search (`/`/`?`/`n`/`N`) reusing `harbor-server`'s existing cooperative scrollback search engine if requested later.
- Consider an opt-in alternate-screen Copy mode toggle if users request mouse-free copying from full-screen TUIs beyond Quick Select (`#317`).
