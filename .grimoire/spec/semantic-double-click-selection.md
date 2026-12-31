# Semantic Double-Click Smart Selection

**Updated:** 2026-12-31
**Sources:** [Issue #319](https://github.com/wangjq4214/harbor/issues/319) (Parent: [Issue #269](https://github.com/wangjq4214/harbor/issues/269)), User clarification conversation (2026-12-31, A1–A3), [selection_model.rs](../../crates/harbor-terminal/src/selection_model.rs), [pointer.rs](../../crates/harbor-terminal/src/pointer.rs), [implicit_link.rs](../../crates/harbor-terminal/src/implicit_link.rs)
**ADRs:** [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0044](../adr/0044-unicode-text-unit-and-presentation-width-policy.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0126](../adr/0126-implicit-ctrl-click-links-and-local-file-uri-policy.md)

## Requirements

1. **Logical-line, soft-wrap-aware smart selection in `harbor-terminal`:**
   - Double-clicking (`click_count == 2` in `SelectionModel::press`) resolves semantic tokens across the visible soft-wrapped logical line (`TerminalSnapshot::wrapped` / `is_wrapped_at_generation`) rather than stopping at physical row wraps.
   - Normalize `wide_continuation` cells to their lead cell and account for multi-scalar text units (`Cell::suffix()`) per [ADR 0044](../adr/0044-unicode-text-unit-and-presentation-width-policy.md).
   - Keep all selection matching and state GPU-independent inside `harbor-terminal` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)).
   - Commit resolved selections as `ContentAnchor`s via `PointerInteraction::commit_selection` so selections survive scrollback and primary-buffer reflow per [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md), working identically across regular panes, split panes, and the `Floating Scratchpad Terminal` without changing `harbor-ipc` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).

2. **Semantic token priority order:**
   Double-clicking resolves the clicked cell against the visible logical line in strict precedence order:
   1. **Explicit OSC 8 hyperlink:** If the clicked cell carries `cell.hyperlink().is_some()`, select the contiguous span on the visible logical line sharing that `HyperlinkId`.
   2. **URLs:** Detect `http://`, `https://`, `mailto:`, `file://`, and other common URI schemes (`ssh://`, `ftp://`, etc.) with a non-empty host/body, reusing or aligning with `implicit_link.rs` stopper rules and trailing punctuation / unbalanced `)` `]` trimming ([ADR 0126](../adr/0126-implicit-ctrl-click-links-and-local-file-uri-policy.md)).
   3. **Local file & directory paths:** Detect Windows drive paths (`C:\...`, `C:/...`), UNC paths (`\\server\share\...`), Unix absolute/relative/home paths (`/foo/bar`, `./foo`, `../bar`, `~/baz`), and relative path segments containing `/` or `\`, optionally including trailing `:line` or `:line:col` suffixes (e.g., `crates/harbor-terminal/src/selection_model.rs:42:10`), while trimming unrelated trailing sentence punctuation.
   4. **Email addresses, IP/host:port, and UUIDs:** Detect `user@host.tld`, IPv4/host with optional `:port` (e.g., `127.0.0.1:8080`, `localhost:3000`), and standard hyphenated UUIDs.
   5. **Quoted & paired-bracket spans:**
      - Double-clicking **directly on** a quote delimiter (`"`, `'`, `` ` ``) or paired bracket (`(`, `)`, `[`, `]`, `{`, `}`, `<`, `>`) on the visible logical line locates the matching pair (with nesting support for brackets, same-logical-line pairing for quotes) and selects the **inner content** (excluding the outer delimiter cells).
      - *(Explicit assumption)* If the matched pair is empty (adjacent delimiters such as `""` or `()`) or has no matching counterpart on the visible logical line, fall back to a zero-width selection (cleared on release), matching existing separator behavior.
      - Double-clicking **inside** a quoted or bracketed span does **not** select the entire span; it resolves the normal semantic token (`OSC 8 > URL > Path > Email/IP:port > Compound identifier > Word/CJK`) at the clicked cell.
   6. **Compound identifiers:** Select `kebab-case` (e.g., `harbor-terminal`, `--no-default-features`), dotted identifiers/versions/filenames (e.g., `v1.2.3`, `Cargo.toml`, `foo.bar`), Rust/C++ scoped paths (`foo::bar`), and `snake_case` / alphanumeric identifiers (`_`, Unicode alphanumerics), trimming leading or trailing standalone punctuation (e.g., trailing `.` or `-` when not part of the token).
   7. **Ordinary words & CJK fallback:** Preserve existing CJK consecutive-run grouping and wide-cell lead/continuation handling, and return a zero-width selection on whitespace or unmatched punctuation separators.

3. **Double-click + drag (`SelectionGranularity::Word`) behavior:**
   - *(Explicit assumption)* Preserve the initial double-clicked semantic span as a stable anchor unit when dragging forward or backward, and snap the moving drag endpoint (`snap_word_cursor`) using the same logical-line semantic token boundaries (falling back to single-character CJK boundaries when dragging across CJK runs).

4. **Zero-config built-in defaults:**
   - Provide built-in defaults only; do not add a `[selection]` table or keys to `config.toml` and do not bump `harbor-ipc` `PROTOCOL_VERSION`.

5. **Bilingual documentation and verification gates:**
   - Update user documentation in lockstep (e.g., `docs/terminal/concepts.md` and `docs/zh-CN/terminal/concepts.md`, or `docs/app/getting-started.md` and `docs/zh-CN/app/getting-started.md` per [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)).
   - Satisfy [Issue #319](https://github.com/wangjq4214/harbor/issues/319) quality gates: `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (including `check_docs.py` and `check_layout.py`), and interactive Windows GUI/GPU verification evidence when applicable.

## Solution

Keep all semantic token matching and word-drag snapping inside `harbor-terminal` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)), reusing `TerminalSnapshot` logical-line reconstruction and `ContentAnchor` projection without altering `harbor-ipc` or `harbor-config`:

- **Logical-line builder:** Extract visible soft-wrapped logical lines from `TerminalSnapshot` using `TerminalSnapshot::wrapped` / `is_wrapped_at_generation`, mapping UTF-8 byte offsets back to `(generation, col)` cell spans while normalizing `wide_continuation` cells to their lead column and preserving `Cell::suffix()` scalars ([ADR 0044](../adr/0044-unicode-text-unit-and-presentation-width-policy.md)).
- **Semantic token resolver:** Evaluate the clicked cell against the visible logical line in priority order (`OSC 8 > URL > Path > Email/IP:port > Delimiter inner span > Compound identifier > Word/CJK`), aligning URL candidate scanning and trailing-boundary trimming with [implicit_link.rs](../../crates/harbor-terminal/src/implicit_link.rs) ([ADR 0126](../adr/0126-implicit-ctrl-click-links-and-local-file-uri-policy.md)).
- **Selection model & pointer integration:** Wire the resolver into `SelectionModel::press` (`click_count == 2` / `find_word_range`) and `SelectionModel::snap_word_cursor` in [selection_model.rs](../../crates/harbor-terminal/src/selection_model.rs), keeping `PointerInteraction::commit_selection` ([pointer.rs](../../crates/harbor-terminal/src/pointer.rs)) responsible for `ContentAnchor` commitment and resize/reflow projection ([ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md)).

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Logical-line & cell mapping | `TerminalSnapshot` → Semantic token resolver | Visible grid cells, `wrapped` / `is_wrapped_at_generation`, `wide_continuation`, `Cell::suffix()`, `hyperlink()` | Contiguous logical-line text with bidirectional byte-offset ↔ `(generation, col)` cell mapping |
| Semantic range & drag snapping | Semantic token resolver → `SelectionModel` | Clicked `(generation, col)` or drag `(generation, col)` + anchor `(generation, col)` | Exact token `((start_gen, start_col), (end_gen, end_col))` for `find_word_range` and word-boundary snap endpoint for `snap_word_cursor` |
| Anchor & server-authoritative persistence | `SelectionModel` → `PointerInteraction` | Resolved `SelectionRange` on double-click / drag | `ContentAnchor` commitment across scrollback, primary reflow, and all pane types with zero `harbor-ipc` changes |

## End-to-End Tests

### Explicit OSC 8 hyperlink and URL selection across soft wraps
- **Given:** A terminal screen containing (a) a contiguous `OSC 8` hyperlink spanning multiple cells and (b) a bare `https://example.com/path?a=1&b=(2).` URL wrapping across two soft-wrapped physical rows (`wrapped == true`).
- **When:** The user double-clicks on any cell within the `OSC 8` span, or double-clicks on any cell inside the wrapped URL.
- **Then:** The `OSC 8` double-click selects the entire contiguous `HyperlinkId` span; the URL double-click selects `https://example.com/path?a=1&b=(2)` across the soft-wrap boundary while excluding the trailing sentence `.` and preserving balanced `(2)`.

### Local paths with line/column suffixes and Windows/Unix formats
- **Given:** A terminal line containing `Error at crates/harbor-terminal/src/selection_model.rs:42:10,` and `C:\Users\dev\my-project\main.rs`.
- **When:** The user double-clicks on a character inside either path (or on its `:42:10` suffix).
- **Then:** The entire path including `:42:10` (excluding trailing `,`) or `C:\Users\dev\my-project\main.rs` is selected as one token.

### Delimiter click vs. inner token click for quotes and brackets
- **Given:** A terminal line containing `"https://example.com/a-b"` and `foo(bar_baz, [1, 2])` and an empty pair `""`.
- **When:** The user double-clicks (a) on the opening `"` or `(` delimiter, (b) on `example.com` or `bar_baz` inside the delimiters, and (c) on `"` of `""`.
- **Then:** Case (a) selects `https://example.com/a-b` or `bar_baz, [1, 2]` excluding outer delimiters (honoring nested brackets); case (b) selects only the inner URL or `bar_baz` identifier; case (c) produces a zero-width selection that clears on release.

### Compound identifiers, Email/IP:port/UUID, and CJK fallback
- **Given:** Terminal lines containing `harbor-terminal`, `v1.2.3`, `foo::bar`, `user@example.com`, `127.0.0.1:8080`, `550e8400-e29b-41d4-a716-446655440000`, and a mixed CJK + ASCII run (consecutive CJK ideographs adjacent to `english`).
- **When:** The user double-clicks on a cell inside each token, or double-clicks on whitespace/unmatched punctuation.
- **Then:** Each semantic token is selected cleanly without trailing standalone punctuation; double-clicking on CJK selects only the consecutive CJK run while double-clicking on `english` selects only `english`; whitespace/unmatched punctuation clears on release.

### Double-click drag expansion and scrollback/reflow stability
- **Given:** A line containing `cd D:\Code\harbor && cargo test`.
- **When:** The user double-clicks on `D:\Code\harbor` and drags forward onto `cargo`, then scrolls or resizes/reflows the primary screen.
- **Then:** Dragging extends the selection cleanly from the start of `D:\Code\harbor` to the end of `cargo` (and snapping backward across earlier tokens preserves the initial token's right boundary); committed `ContentAnchor`s track the selected text across scrollback and reflow.

## Decisions

- **Choice:** Double-clicking directly on a quote (`"`, `'`, `` ` ``) or paired bracket (`()`, `[]`, `{}`, `<>`) selects the inner content excluding outer delimiters, while double-clicking inside resolves the normal inner semantic token (`OSC 8 > URL > Path > Email/IP:port > Compound identifier > Word/CJK`).
  - **Reason/source:** Confirmed by user (2026-12-31, A1).
- **Choice:** Support the full terminal semantic token set with priority `OSC 8 > URL > Path (with optional :line/:line:col) > Email/IP:port/UUID > Delimiter-inner > Compound identifier (kebab-case / dotted / :: / snake_case) > Word/CJK`, spanning soft-wrapped visible logical lines.
  - **Reason/source:** Confirmed by user (2026-12-31, A2).
- **Choice:** Use zero-config built-in defaults without adding `[selection]` settings to `config.toml` or changing `harbor-ipc`, and author a living spec before implementation.
  - **Reason/source:** Confirmed by user (2026-12-31, A3); [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md).
- **Choice:** *(Explicit assumption)* Empty matched delimiter pairs (e.g., `""`, `()`) or unmatched delimiters on the visible logical line fall back to zero-width selection (cleared on release), matching existing separator behavior.
  - **Reason/source:** Keeps unmatched or empty delimiter clicks harmless and consistent with existing `SelectionModel::release` clearing behavior.
- **Choice:** *(Explicit assumption)* Double-click + drag (`SelectionGranularity::Word`) preserves the initial semantic span as the anchor unit and snaps the moving drag endpoint (`snap_word_cursor`) to logical-line semantic token boundaries (retaining single-character CJK boundaries when dragging across CJK runs).
  - **Reason/source:** Keeps initial double-click and subsequent word-wise drag semantically consistent without regressing existing CJK drag tests.

## Test Plan

- **Unit tests (`harbor-terminal`):**
  - Extend [selection_model/tests.rs](../../crates/harbor-terminal/src/selection_model/tests.rs) and/or dedicated smart-selection unit tests covering all priority levels (`OSC 8`, URLs across soft wraps, Windows/UNC/Unix/`:line:col` paths, email/`IP:port`/UUID, quote/bracket delimiter inner selection & nesting & empty/unmatched fallback, `kebab-case`/dotted/`::`/`snake_case`, CJK & wide-cell continuation normalization, trailing punctuation trimming, and `snap_word_cursor` forward/backward drag).
  - Verify existing `SelectionModel` and `PointerInteraction` tests (including reflow `ContentAnchor` reprojection) continue passing.
- **Quality gates:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
- **Manual verification:**
  - Interactive Windows GUI check verifying double-click and double-click-drag on URLs, paths, quoted spans, brackets, and soft-wrapped lines across regular/split panes and scratchpad.

## Out of Scope

- Keyboard modal selection modes: Quick Select / Hints (`#317`) and Vi / Copy mode (`#318`).
- `Alt+drag` rectangular block selection (`#320`).
- User-configurable regex patterns or `word_separators` in `config.toml`.
- Cross-scrollback-eviction matching beyond the visible `TerminalSnapshot` logical line.

## Future Evolution

- If user customization (`word_separators` or custom semantic matchers) is requested later, expose a `[selection]` table in `harbor-config` and pass rules via `harbor-ipc` without altering the core matching interface in `harbor-terminal`.
