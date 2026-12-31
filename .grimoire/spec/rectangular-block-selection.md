# Rectangular Block Selection (Alt+Drag)

**Updated:** 2026-12-31
**Sources:** [Issue #320](https://github.com/wangjq4214/harbor/issues/320) (Parent: [Issue #269](https://github.com/wangjq4214/harbor/issues/269)), User clarification conversation (2026-12-31, A1–A4), [model.rs](../../crates/harbor-terminal/src/model.rs), [selection_model.rs](../../crates/harbor-terminal/src/selection_model.rs), [pointer.rs](../../crates/harbor-terminal/src/pointer.rs), [logical_content.rs](../../crates/harbor-terminal/src/logical_content.rs), [selection.rs](../../crates/harbor-terminal/src/render/selection.rs), [codec.rs](../../crates/harbor-ipc/src/codec.rs), [input_map.rs](../../crates/harbor-app/src/terminal_view/input_map.rs)
**ADRs:** [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0044](../adr/0044-unicode-text-unit-and-presentation-width-policy.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0055](../adr/0055-multi-encoding-mouse-reporting.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)

## Requirements

1. **Alt+drag gesture latching and isolation from linear selection:**
   - Holding `Alt` (`modifiers.alt == true`) on primary-button press (`TerminalPointerPhase::Down`, `TerminalPointerButton::Left`) starts a rectangular block selection (`Block` mode) at the pressed cell.
   - Releasing `Alt` mid-drag keeps the active drag in `Block` mode until pointer release or cancel.
   - `Alt+click` operates at single-cell character granularity, ignores double-click word and triple-click line click-chains, and suppresses `OSC 8` and implicit URL hyperlink activation.
   - Normal linear drag selection (single-, double-, and triple-click) when `Alt` is not held remains completely unaffected.
   - *(Explicit assumption)* `Alt+click` without dragging to a different cell produces an empty selection that clears on release, matching linear single-click behavior; viewport-edge auto-scroll during `Alt+drag` reuses existing `SelectionModel` auto-scroll behavior.

2. **Rectangular geometry and visual highlight rendering:**
   - For a block selection between `anchor` and `cursor` in generation-column space, the selected region covers physical rows `start_row..=end_row` (`min(anchor.generation, cursor.generation)..=max(anchor.generation, cursor.generation)`) and columns `left_col..=right_col` (`min(anchor.col, cursor.col)..=max(anchor.col, cursor.col)`), independent of drag direction (top-left→bottom-right, bottom-right→top-left, top-right→bottom-left, bottom-left→top-right).
   - `VisibleSelection` clamps visible rows to the viewport and exposes `row_col_range(row)` as `(left_col, right_col)` (clamped to `0..snap.cols - 1`) for every visible row in the block, so selection background quads ([selection.rs](../../crates/harbor-terminal/src/render/selection.rs)), incremental dirty-range deltas (`push_delta_dirty_ranges`), and selection foreground overrides (`text.rs`, `decoration.rs`, `box_drawing.rs`, `sequence.rs`) render the exact rectangular block cleanly.

3. **Clipboard copy semantics (`selected_text`):**
   - Each physical row in `start_row..=end_row` is extracted across `[left_col, right_col]` and joined with `\n`, including across soft-wrapped rows.
   - Preserve leading and internal spaces inside `[left_col, right_col]` to maintain column alignment; trim trailing spaces (and unwritten cells) at the end of each extracted row.
   - Wide characters (CJK / 2-cell emoji per [ADR 0044](../adr/0044-unicode-text-unit-and-presentation-width-policy.md)) use **lead-cell inclusion**: a glyph is included if and only if its lead column (`source_span.start_col`) satisfies `left_col <= source_span.start_col <= right_col` (consistent with existing linear `selected_text`, avoiding pulling in an unselected wide character whose continuation cell lies at `left_col`).
   - Validate retained buffer integrity consistently with existing `logical_content::selected_text` decode checks.

4. **VT mouse tracking, scrollback, and resize/reflow lifecycle:**
   - Preserve [ADR 0055](../adr/0055-multi-encoding-mouse-reporting.md): when VT mouse tracking is enabled, mouse events continue forwarding to the application rather than being hijacked for local `Alt+drag` block selection.
   - Preserve active rectangular block selections across normal viewport scrolling and new PTY output while retained in scrollback (generation-tracked), and clear them on primary-buffer resize/reflow (or scrollback eviction/invalidation), non-modifier key press, `Escape`, or alt-screen transitions.

5. **Client-server IPC and zero-config scope:**
   - Keep selection state and text extraction GPU-independent inside `harbor-terminal` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)).
   - Extend `SelectionBounds` with a selection mode (`Linear` vs `Block`) and serialize it in `harbor-ipc` (bumping `PROTOCOL_VERSION` from `29` to `30` per [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)) so regular panes, split panes, and the floating scratchpad render rectangular selections identically.
   - Zero-config built-in behavior (no new `config.toml` keys).

6. **Bilingual documentation and quality gates:**
   - Update English and Simplified Chinese user documentation in lockstep ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)) documenting `Alt+drag` rectangular block selection.
   - Satisfy [Issue #320](https://github.com/wangjq4214/harbor/issues/320) gates: `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, `pwsh -NoProfile -File scripts/dev/check_quick.ps1`, and interactive Windows GUI/GPU verification evidence when applicable.

## Solution

Keep selection state, normalization, geometry, and copy extraction inside `harbor-terminal` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)), extending the existing `SelectionBounds` contract across `harbor-ipc` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)):

- **Selection mode & bounds ([model.rs](../../crates/harbor-terminal/src/model.rs)):** Introduce `SelectionMode` (`Linear` default, `Block`) on `SelectionBounds` so linear and rectangular bounds share a single DTO with mode-aware normalization (row-major reading order for `Linear`; min/max row and independent min/max column for `Block`).
- **Pointer & selection model ([pointer.rs](../../crates/harbor-terminal/src/pointer.rs), [selection_model.rs](../../crates/harbor-terminal/src/selection_model.rs)):** Pass `event.modifiers.alt` from `PointerInteraction::handle_left_down` into `SelectionModel` press handling to latch `Block` mode at single-cell granularity, bypass multi-click chains, and suppress `OSC 8` / implicit URL hyperlink press capture. Retain generation-based block bounds across scrolling and new PTY output while clearing block selections on primary-buffer resize/reflow (or scrollback eviction/invalidation), non-modifier key press, `Escape`, or alt-screen transitions.
- **Copy extraction ([logical_content.rs](../../crates/harbor-terminal/src/logical_content.rs)):** Handle `Block` mode in `selected_text` by slicing each physical row in `start_row..=end_row` across `[left_col, right_col]`, joining physical rows with `\n`, preserving leading/internal spaces, trimming trailing spaces/unwritten cells per row, applying lead-cell inclusion for wide characters ([ADR 0044](../adr/0044-unicode-text-unit-and-presentation-width-policy.md)), and keeping full-stream decode validation intact.
- **Rendering ([selection.rs](../../crates/harbor-terminal/src/render/selection.rs)):** Carry `SelectionMode` on `VisibleSelection` so `row_col_range(row)` returns `(left_col, right_col)` (clamped to `0..snap.cols - 1`) for every visible row in a block selection. Existing background quad emission, `push_delta_dirty_ranges`, and foreground override consumers (`text.rs`, `decoration.rs`, `box_drawing.rs`, `sequence.rs`) reuse `row_col_range` and `contains`.
- **IPC projection ([codec.rs](../../crates/harbor-ipc/src/codec.rs)):** Serialize `SelectionMode` with `SelectionBounds` and bump `harbor-ipc` `PROTOCOL_VERSION` from `29` to `30` so server-owned selections render identically across regular panes, split panes, and the floating scratchpad.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Pointer press to selection state | `PointerInteraction::handle_left_down` → `SelectionModel` | Left-button press cell, `event.modifiers.alt`, active VT mouse-tracking check ([ADR 0055](../adr/0055-multi-encoding-mouse-reporting.md)) | Latched `Block` mode at single-cell granularity with click-chain and hyperlink suppression |
| Selection bounds to copy extraction | `SelectionModel` → `logical_content::selected_text` | Normalized `SelectionBounds` with `SelectionMode` | Physical `\n`-joined rows sliced to `[left_col, right_col]` with trailing spaces trimmed and lead-cell wide-char inclusion |
| Server-to-client selection projection | `harbor-server` → `harbor-ipc` (`PROTOCOL_VERSION` 30) → `harbor` client | Encoded `SelectionBounds` including `SelectionMode` | Identical linear/block selection bounds across regular, split, and scratchpad panes |
| Bounds to highlight and foreground rendering | `SelectionBounds` → `VisibleSelection` → terminal render layers | Snapshot viewport bounds and `SelectionMode` | Per-row `(col_start, col_end)` coverage for selection quads, incremental dirty ranges, and foreground overrides |

## End-to-End Tests

### Four-direction Alt+drag, mid-drag Alt release, and aligned table copy
- **Given:** A terminal screen showing a space-aligned multi-column table (e.g., rows with leading, internal, and trailing spaces, plus shorter rows).
- **When:** The user holds `Alt`, presses left mouse button at one corner of a column slice, optionally releases `Alt` mid-drag, drags to the opposite corner across any of the four directions (TL→BR, BR→TL, TR→BL, BL→TR), releases the button, and copies the selection.
- **Then:** The highlighted region forms the exact rectangle `[min_row..=max_row] × [min_col..=max_col]` regardless of drag direction or mid-drag `Alt` release; copied text joins physical rows with `\n`, preserves leading/internal alignment spaces within `[left_col, right_col]`, and trims trailing spaces and unwritten cells on each line.

### Wide characters (CJK / 2-cell emoji) at block boundaries
- **Given:** Lines containing CJK or 2-cell emoji characters aligned so that one wide glyph starts before `left_col` with its continuation cell at `left_col`, and another wide glyph starts at `right_col` with its continuation cell at `right_col + 1`.
- **When:** The user performs `Alt+drag` over `[left_col, right_col]` and copies the selection.
- **Then:** The wide glyph whose lead cell is before `left_col` is excluded; the wide glyph whose lead cell is at `right_col` is included (lead-cell inclusion rule, matching existing linear `selected_text`).

### Soft-wrapped rows sliced as physical lines
- **Given:** Logical output that soft-wraps across multiple physical rows.
- **When:** The user performs `Alt+drag` spanning multiple physical rows of the wrapped content and copies the selection.
- **Then:** Each physical row slice within `[left_col, right_col]` is emitted on its own `\n`-separated line with trailing spaces trimmed per row.

### Non-interference with linear selection, hyperlinks, and VT mouse tracking
- **Given:** Output containing `OSC 8` hyperlinks, implicit URLs, and multi-word text, tested both with VT mouse tracking disabled and enabled.
- **When:** (a) The user clicks, double-clicks, triple-clicks, or drags without `Alt`; (b) the user `Alt+click`s repeatedly on the same cell or on a hyperlink with VT mouse tracking disabled; (c) the user `Alt+drag`s with VT mouse tracking enabled.
- **Then:** Case (a) behaves identically to existing linear selection and click-chain semantics; case (b) stays at single-cell `Block` granularity without triggering word/line selection or activating the hyperlink (clearing on release if no drag occurred); case (c) forwards mouse events to the application per [ADR 0055](../adr/0055-multi-encoding-mouse-reporting.md) without starting local block selection.

### Scrollback retention, resize/reflow clearing, and IPC parity
- **Given:** An active rectangular block selection across visible rows in a `harbor-server`-backed pane.
- **When:** (a) New PTY output arrives or the viewport scrolls while the selected generations remain retained; (b) the pane undergoes primary-buffer resize/reflow (or eviction, non-modifier key press, `Escape`, or alt-screen transition).
- **Then:** Case (a) keeps the rectangular selection visible at the same generation-column coordinates across `harbor-ipc` (`PROTOCOL_VERSION` 30); case (b) clears the active block selection cleanly.

## Decisions

- **Choice:** Latch `Block` mode on left-button press when `modifiers.alt` is held; keep `Block` mode for the rest of the drag even if `Alt` is released mid-drag; suppress double-/triple-click chains and hyperlink activation on `Alt+click`.
  - **Reason/source:** Confirmed by user (2026-12-31, A1).
- **Choice:** Copy rectangular blocks by joining physical rows with `\n`, trimming trailing spaces per extracted row (while preserving leading/internal alignment spaces), and using lead-cell inclusion for wide characters (CJK / 2-cell emoji).
  - **Reason/source:** Confirmed by user (2026-12-31, A2); aligns with existing `logical_content::selected_text` and [ADR 0044](../adr/0044-unicode-text-unit-and-presentation-width-policy.md).
- **Choice:** Keep VT mouse tracking precedence unchanged per [ADR 0055](../adr/0055-multi-encoding-mouse-reporting.md); retain active block selections across normal scrolling and new output while clearing them on primary-buffer resize/reflow.
  - **Reason/source:** Confirmed by user (2026-12-31, A3); [ADR 0055](../adr/0055-multi-encoding-mouse-reporting.md), [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md).
- **Choice:** Track this capability as a living spec at `.grimoire/spec/rectangular-block-selection.md` prior to implementation, with zero-config defaults and `SelectionBounds` carrying `SelectionMode` over `harbor-ipc` (`PROTOCOL_VERSION` 30).
  - **Reason/source:** Confirmed by user (2026-12-31, A4); [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md).
- **Choice:** *(Explicit assumption)* `Alt+click` without dragging to another cell creates an empty selection that clears on release, and viewport-edge auto-scroll during `Alt+drag` reuses existing `SelectionModel` auto-scroll behavior.
  - **Reason/source:** Matches existing linear single-click and drag auto-scroll behavior without introducing new gesture semantics.

## Test Plan

- **Unit tests (`harbor-terminal`):**
  - `selection_model/tests.rs`: Four-direction block normalization, mid-drag `Alt` release latching, click-chain suppression under `Alt`, `Alt+click` empty release clearing, non-interference with linear selection, scrollback retention, and clearing on resize/reflow, key press, `Escape`, and alt-screen transition.
  - `logical_content.rs`: Table column extraction with leading/internal space preservation and per-row trailing space/unwritten cell trimming, soft-wrapped physical row `\n` joining, wide-character (CJK / 2-cell emoji) lead-cell inclusion at left and right edges, and decode-error validation.
  - `render/selection.rs`: `VisibleSelection::from_snapshot` and `row_col_range` for `Block` mode (viewport clamping, off-screen omission) and `push_delta_dirty_ranges` incremental updates.
  - `pointer.rs`: `Alt+left-down` latching, hyperlink (`OSC 8` and implicit URL) suppression, and VT mouse-tracking precedence per [ADR 0055](../adr/0055-multi-encoding-mouse-reporting.md).
- **Unit tests (`harbor-ipc`):**
  - Codec round-trip tests for `SelectionBounds` with both `Linear` and `Block` modes and updated `PROTOCOL_VERSION` (`30`).
- **Quality gates:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
- **Manual / GPU verification:**
  - Interactive Windows GUI/GPU check verifying `Alt+drag` highlight rendering, foreground contrast override, and clipboard copy on aligned tables, CJK text, and soft-wrapped output across regular panes, split panes, and the floating scratchpad.

## Out of Scope

- Dynamic mid-drag switching between linear and block selection when pressing or releasing `Alt`.
- A modifier to bypass VT mouse tracking for local `Alt+drag` selection (e.g., `Shift+Alt+drag`).
- Preserving or reprojecting rectangular block selections across primary-buffer resize/reflow.
- Keyboard modal visual-block selection (Vi / Copy mode `#318`).
- New `config.toml` keys or customization settings for selection behavior.

## Future Evolution

- If a mouse-tracking bypass modifier or keyboard visual-block selection mode (`#318`) is requested later, it can reuse `SelectionMode::Block` on `SelectionBounds` and the existing `VisibleSelection` / `selected_text` block code paths.
