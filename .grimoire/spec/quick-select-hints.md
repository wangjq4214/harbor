# Quick Select / Hints Mode

**Updated:** 2026-12-31
**Sources:** [Issue #317](https://github.com/wangjq4214/harbor/issues/317) (Parent: [Issue #269](https://github.com/wangjq4214/harbor/issues/269)), User clarification conversation (2026-12-31, A1–A4), [implicit_link.rs](../../crates/harbor-terminal/src/implicit_link.rs), [smart_selection.rs](../../crates/harbor-terminal/src/smart_selection.rs), [registry.rs](../../crates/harbor-app/src/command/registry.rs), [popups.rs](../../crates/harbor-app/src/overlay/popups.rs), [pane_registry.rs](../../src/remote_session/pane_registry.rs), [paste.rs](../../src/remote_session/paste.rs), [pane_overlays.rs](../../crates/harbor-app-ui/src/workspace/pane_overlays.rs)
**ADRs:** [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0044](../adr/0044-unicode-text-unit-and-presentation-width-policy.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md), [ADR 0064](../adr/0064-widget-and-application-component-ownership.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0077](../adr/0077-extensible-exclusive-application-popups.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0126](../adr/0126-implicit-ctrl-click-links-and-local-file-uri-policy.md), [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)

## Requirements

1. **Visible-viewport token detection in `harbor-terminal`:**
   - Keep all token detection and hint-label assignment GPU-independent inside `harbor-terminal` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)), operating strictly on the target session's visible `TerminalSnapshot`.
   - Reconstruct visible soft-wrapped logical lines via `TerminalSnapshot::wrapped`, normalizing `wide_continuation` cells to their lead cell and accounting for multi-scalar text units (`Cell::suffix()`) per [ADR 0044](../adr/0044-unicode-text-unit-and-presentation-width-policy.md), following the pattern established in [implicit_link.rs](../../crates/harbor-terminal/src/implicit_link.rs) and [smart_selection.rs](../../crates/harbor-terminal/src/smart_selection.rs).
   - Detect five built-in token categories on the visible viewport:
     1. **URLs:** `http://`, `https://`, and common URI schemes (aligning stopper and balanced-delimiter / trailing-punctuation trimming with [implicit_link.rs](../../crates/harbor-terminal/src/implicit_link.rs) and [ADR 0126](../adr/0126-implicit-ctrl-click-links-and-local-file-uri-policy.md)).
     2. **Paths:** Windows drive paths (`C:\...`, `C:/...`), UNC paths (`\\server\share\...`), Unix absolute/relative/home paths (`/foo/bar`, `./foo`, `../bar`, `~/baz`), and relative slash-delimited paths, with optional trailing `:line` or `:line:col` suffixes while trimming unrelated trailing sentence punctuation.
     3. **UUIDs:** Standard hyphenated 8-4-4-4-12 hexadecimal UUIDs (`xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`).
     4. **IP addresses:** IPv4 (e.g., `127.0.0.1`, optional `:port`) and bracketed or standard IPv6 addresses (with optional `:port`).
     5. **Git SHAs:** 7–40 hexadecimal character hashes bounded by non-alphanumeric boundaries, avoiding false-positive matches on pure-decimal numbers or substrings inside longer words.
   - Resolve overlapping candidates deterministically into non-overlapping visible matches in strict precedence order: `URL > Path > UUID > IP > Git SHA` (on same-priority ties, prefer earlier start offset, then longer span).

2. **Prefix-free short label assignment & incremental prefix filtering:**
   - *(Explicit assumption)* Assign short 1–2 character prefix-free labels using a built-in home-row-first lowercase ASCII alphabet (e.g., `asdfghjklqwertyuiopzxcvbnm`) so every visible match can be selected immediately without pressing `Enter`.
   - *(Explicit assumption)* Assign labels in deterministic visual order (ordered bottom-to-top or nearest-to-cursor so the most recent terminal output receives the shortest 1-character labels, assigning distinct labels per visible occurrence).
   - As the user types label characters, filter and highlight only candidates matching the current prefix; `Backspace` removes the last typed prefix character; unmatched keys that complete no remaining prefix are ignored and consumed without leaking to the PTY.

3. **Trigger, target scope, and Copy/Paste action ergonomics:**
   - Expose a palette-visible command (e.g., `terminal.quick-select`, `"Quick Select hints"`) in [registry.rs](../../crates/harbor-app/src/command/registry.rs) with default shortcut `Ctrl+Shift+Space` and `AvailabilityPolicy::ActiveTerminal` ([ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md)).
   - Scan **only the currently focused terminal** resolved via `RemotePaneRegistry::target_terminal_session_id` (covering the active workspace pane, or the `Floating Scratchpad Terminal` when expanded and focused per [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)).
   - *(Explicit assumption)* Operate in both primary and alternate screens (e.g., `vim`, `tmux`, `less`, TUI agents) since matching reads only the visible `TerminalSnapshot`.
   - Follow WezTerm-style copy/paste selection ergonomics:
     - Prefix characters match case-insensitively.
     - Typing the **final** character of a label in **lowercase** (without Shift) copies the matched token text to the system clipboard via `arboard`.
     - Typing the **final** character of a label in **uppercase / with Shift** pastes the matched token text directly into the focused terminal via `ClientMessage::PasteText` without modifying `harbor-ipc` `PROTOCOL_VERSION` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).

4. **Modal overlay lifecycle & zero interference when inactive:**
   - *(Explicit assumption)* Participate in `PopupSlot` under `FocusScope::modal(true)` ([ADR 0077](../adr/0077-extensible-exclusive-application-popups.md)), remaining mutually exclusive with Search, Command Palette, Confirmation, and other popups.
   - *(Explicit assumption)* Freeze the captured visible matches and assigned labels on entry so live streaming PTY output does not shift hint labels while the user is typing.
   - Render hint labels **natively inside the terminal grid** (`harbor-terminal::render`) using the terminal's own monospace font, exact cell bounds (`cell_width × line_height`), and terminal `Palette` colors—replacing the underlying 1–2 characters with opaque terminal-theme fills (`Palette::normal[3]`) and high-contrast ink without rounded UI stickers, borders, or peeking glyphs, paired with a subtle `0.14` terminal-theme span tint, without mutating `TerminalSnapshot`.
   - Render a minimalist typographic glass status pill in the bottom-right corner (`harbor-app-ui` `view!` composition per [ADR 0064](../adr/0064-widget-and-application-component-ownership.md) and [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)) using text contrast hierarchy and terminal-theme accent text without gray keycap boxes or borders.
   - Exit Quick Select mode cleanly upon completing a copy/paste action, pressing `Esc` or `Ctrl+C`, clicking outside, switching tabs/panes, resizing the target viewport, or closing/collapsing the target session.
   - *(Explicit assumption)* When invoked on a viewport with zero detected tokens, exit immediately without entering an empty modal and emit a quiet non-blocking notice via `NotificationCard` ([ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md)).
   - Guarantee zero modal keybinding interference with normal terminal input when Quick Select mode is inactive.

5. **Built-in defaults only & bilingual docs / quality gates:**
   - Ship built-in rules and alphabet only in v1; do not add a `[quick_select]` table or new settings keys to `config.toml` (users can rebind `terminal.quick-select` via existing `[keybindings.*]` per [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md)).
   - Update user documentation in lockstep across English and Simplified Chinese (`docs/` and `docs/zh-CN/` per [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)).
   - Satisfy [Issue #317](https://github.com/wangjq4214/harbor/issues/317) verification gates: `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (including `check_docs.py` and `check_layout.py`), and interactive Windows GUI/GPU verification.

## Solution

Implement Quick Select / Hints mode purely on the client side using existing `TerminalSnapshot`, `RenderViewport`, `PopupSlot`, `arboard`, and `ClientMessage::PasteText` without altering `harbor-ipc` or `harbor-config`:

- **Core matcher & labeler (`harbor-terminal`):** Add a pure visible-viewport hint scanner and prefix-free labeler operating on `TerminalSnapshot` soft-wrapped logical lines, returning matched token strings, per-row `DirtyRange` / cell spans, match category, and assigned 1–2 char labels.
- **Modal state & key router (`harbor-app`):** Register `terminal.quick-select` (`Ctrl+Shift+Space`) in `registry.rs` and add a `QuickSelectState` popup implementing `Popup` (`FocusScope::modal(true)`) inside `PopupSlot`, tracking frozen candidates, current typed prefix, `Backspace` editing, lowercase-copy vs. Shift/uppercase-paste completion, and dismissal.
- **Snapshot capture & action dispatch (`src/remote_session/`):** On `terminal.quick-select`, resolve the single focused session via `target_terminal_session_id`, extract matches from its current `TerminalSnapshot` plus `RenderViewport` geometry (exiting with a quiet notice if empty), and on completion either write to `arboard::Clipboard` (copy) or send `ClientMessage::PasteText` to the target session (Shift/uppercase paste).
- **In-grid hint cell overlay (`harbor-terminal::render`):** Render subtle `0.14` terminal-theme span highlights and opaque full-cell hint replacements (`QuickSelectCellOverlay` in `text_overlay.rs`) directly in the terminal text/quad pass using the terminal's monospace glyph atlas and active `Palette`, completely covering the underlying 1–2 characters.
- **Minimalist modal & status pill (`harbor-app-ui`):** Provide the `ModalOverlay` key router and a typographic-only glass status pill (`Quick Select`, active prefix, and `a-z copy · Shift paste · Esc cancel`) with no gray keycap boxes or borders.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Visible-viewport hint extraction | `TerminalSnapshot` → `harbor-terminal` Quick Select matcher | Current visible grid cells, `wrapped`, `wide_continuation`, `Cell::suffix()`, `cols`/`rows` | Sorted non-overlapping `QuickSelectMatch` list with text, cell spans, and unique prefix-free labels |
| Modal lifecycle & key routing | `harbor-app` `QuickSelectState` ↔ `PopupSlot` & `AppCommand` dispatch | `terminal.quick-select` command, raw key events while modal is active, `Backspace`/`Esc`/`Ctrl+C`/resize/focus-change signals | `FocusScope::modal(true)` isolation, prefix filtering, Copy vs. Shift-Paste resolution, zero interference when inactive |
| In-grid hint cell rendering | `QuickSelectOverlayState` → `harbor-terminal::render` | Target session `QuickSelectHintCell`s, `CellSpan`s, active terminal `Palette` & `GlyphAtlas` | Exact-cell opaque hint glyphs and subtle `0.14` span wash in terminal monospace font |
| Modal input & typographic status pill | `ModalOverlay` + `QuickSelectOverlayState` → `harbor-app-ui` | Active prefix, `FocusScope::modal(true)`, `ShortcutMap` | Modal key routing and minimalist typographic glass status pill via `view!` |
| Action execution | Resolved hint action → Client clipboard / `IpcClient` | Target `SessionIdDto`, matched token string, copy vs. paste disposition | Local clipboard write (`arboard`) or `ClientMessage::PasteText` to `harbor-server` without `harbor-ipc` changes |

## End-to-End Tests

### Token detection across soft wraps and overlap precedence
- **Given:** A focused terminal viewport containing a soft-wrapped `https://example.com/a/b?sha=deadbeef` URL, a Windows path `C:\Users\dev\repo\main.rs:42:10`, a Unix path `./crates/harbor-app/src/lib.rs`, a hyphenated UUID `550e8400-e29b-41d4-a716-446655440000`, an IP `127.0.0.1:8080`, and a 7-char Git SHA `a1b2c3d`.
- **When:** The user presses `Ctrl+Shift+Space` (or invokes `"Quick Select hints"` from Command Palette).
- **Then:** Each token receives a unique prefix-free hint badge aligned to its starting cell across soft-wrapped rows, overlapping sub-tokens (such as hex substrings inside the URL or UUID) do not produce duplicate overlapping hints, and the terminal remains readable.

### Lowercase copy vs. Shift/uppercase paste into focused terminal
- **Given:** Quick Select mode is active on the focused pane (or an expanded `Floating Scratchpad Terminal`) with a token labeled `f` (or two-char `aj`).
- **When:** The user types `f` (or `a` then `j`) in lowercase, vs. typing `F` (or `a` then `J` with Shift).
- **Then:** Lowercase completion copies the exact token to the system clipboard and exits Quick Select mode; Shift/uppercase final-key completion sends `ClientMessage::PasteText` to that focused session and exits Quick Select mode.

### Multi-char prefix filtering, Backspace, invalid keys, and clean dismissal
- **Given:** Quick Select mode is active with more matches than single-character labels, requiring 2-character labels such as `aa` and `as`.
- **When:** The user types `a`, then an unmatched key `z`, then `Backspace`, then `Esc` (or `Ctrl+C`, or clicks outside).
- **Then:** Typing `a` narrows visible hints to `a*` candidates; typing `z` is ignored without closing or leaking to the PTY; `Backspace` restores all candidates; `Esc` / `Ctrl+C` / outside click exits Quick Select mode with zero PTY input leaked.

### Live output freeze, resize/pane-switch auto-exit, and zero-match handling
- **Given:** (a) A running command continues streaming output after Quick Select mode is opened, or (b) the user resizes the window / switches panes while Quick Select mode is active, or (c) the visible viewport contains no matching tokens.
- **When:** Quick Select is opened in (a)/(c) or layout/focus changes in (b).
- **Then:** In (a), captured hint positions and labels stay frozen while active; in (b), Quick Select exits cleanly without applying a stale label; in (c), Quick Select exits immediately with a non-blocking notice and does not trap focus.

### Zero inactive interference and PopupSlot mutual exclusion
- **Given:** Quick Select mode is inactive, or Search / Command Palette is currently open in `PopupSlot`.
- **When:** The user types normal characters (`a`, `f`, `Shift+F`, `Backspace`, `Esc`) in the terminal, or opens Quick Select while Search is active.
- **Then:** Inactive terminal input routes straight to the PTY with no interception; opening Quick Select replaces the active `PopupSlot` occupant cleanly and restores terminal focus on exit.

## Decisions

- **Choice:** Use `Ctrl+Shift+Space` as the default shortcut and scan **only the currently focused terminal** (including an expanded `Floating Scratchpad Terminal` via `target_terminal_session_id`).
  - **Reason/source:** Confirmed by user (2026-12-31, A1); [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md).
- **Choice:** Use WezTerm-style copy/paste ergonomics: lowercase final key copies to clipboard, Shift/uppercase final key pastes into the focused terminal.
  - **Reason/source:** Confirmed by user (2026-12-31, A2); reuses `arboard` and `ClientMessage::PasteText` without modifying `harbor-ipc` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
- **Choice:** Ship built-in defaults only in v1 (URLs, paths, Git SHAs, IPs, UUIDs + built-in home-row-first alphabet) with no `[quick_select]` `config.toml` section.
  - **Reason/source:** Confirmed by user (2026-12-31, A3).
- **Choice:** Deliver requirements via a living spec before implementation.
  - **Reason/source:** Confirmed by user (2026-12-31, A4).
- **Choice:** Render Quick Select hint labels natively inside the terminal grid (`harbor-terminal::render`) using the terminal's monospace font and active `Palette` colors, paired with a minimalist typographic glass status pill (no gray keycap boxes or borders).
  - **Reason/source:** Confirmed by user (2026-12-31, visual polish A1–A2) so hints feel natively fused into the terminal grid rather than floating UI stickers.
- **Choice:** *(Explicit assumption)* Freeze captured visible matches on entry and auto-exit on resize, pane/tab switch, or target session close/collapse.
  - **Reason/source:** Prevents live streaming output from shifting hint labels under the user's fingers.
- **Choice:** *(Explicit assumption)* Enable Quick Select on both primary and alternate screens (`AvailabilityPolicy::ActiveTerminal`).
  - **Reason/source:** Visibility-based extraction is valuable in full-screen TUI tools (`vim`, `tmux`, `less`, CLI agents) and depends only on `TerminalSnapshot`.
- **Choice:** *(Explicit assumption)* Participate in `PopupSlot` under `FocusScope::modal(true)`, ignoring non-matching keys without PTY leakage and exiting immediately with a quiet notice if zero tokens match.
  - **Reason/source:** Aligns modal exclusivity and non-blocking empty feedback with [ADR 0077](../adr/0077-extensible-exclusive-application-popups.md) and [ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md).
- **Choice:** *(Explicit assumption)* Resolve overlapping tokens in order `URL > Path > UUID > IP > Git SHA` and assign prefix-free 1–2 char labels from a home-row-first alphabet in deterministic visual order (bottom-to-top so recent output receives the shortest labels).
  - **Reason/source:** Eliminates ambiguous overlaps and minimizes keystrokes for recent terminal output.

## Test Plan

- **Unit tests (`harbor-terminal`):**
  - Match detection and soft-wrap stitching across URLs, Windows/UNC/Unix/relative paths (with `:line[:col]`), UUIDs, IPv4/IPv6 (with `:port`), and 7–40 char Git SHAs (including word-boundary and false-positive decimal/word rejection).
  - Overlap precedence (`URL > Path > UUID > IP > Git SHA`), wide-cell continuation normalization, and prefix-free label generation under varying match counts (1-char and 2-char label sets).
- **Unit tests (`harbor-app` / `src`):**
  - Command registry and keybinding resolution for `terminal.quick-select` (`Ctrl+Shift+Space`, rebindable via `[keybindings.*]`).
  - Modal key routing: prefix narrowing, `Backspace`, unmatched-key suppression, `Esc`/`Ctrl+C` dismissal, lowercase-copy vs. Shift/uppercase-paste disposition, zero-match immediate exit, `PopupSlot` exclusivity, and zero interference when inactive.
- **UI & quality gates:**
  - `harbor-app-ui` layout/render check for hint badges within constrained viewports.
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - Interactive Windows GUI/GPU verification across primary screen, alternate screen, split panes, and expanded Scratchpad.

## Out of Scope

- Simultaneous scanning across multiple visible split panes.
- User-configurable `[quick_select]` alphabet or custom regex patterns in `config.toml`.
- Direct browser/file opening action from Quick Select hints (beyond Copy and Paste).
- Scanning off-screen scrollback history beyond the visible `TerminalSnapshot`.
- Vi / Copy mode (`#318`), semantic double-click smart selection (`#319`), and `Alt+drag` rectangular block selection (`#320`).

## Future Evolution

- Add an optional `[quick_select]` section in `harbor-config` if custom regex patterns, custom label alphabets, or URL-open modifiers are requested later.
- Support optional multi-pane visible scanning across all panes in the active tab.
