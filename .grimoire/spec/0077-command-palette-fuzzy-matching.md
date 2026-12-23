# Command Palette Fuzzy Matching and Highlighting

**Spec ID:** 0077
**Status:** Draft
**Date:** 2026-12-23
**Sources:** [GitHub Issue #270](https://github.com/wangjq4214/harbor/issues/270) (`Command Palette fuzzy matching and matched-character highlighting`), [`0030-command-palette.md`](./0030-command-palette.md), [ADR 0064](../adr/0064-widget-and-application-component-ownership.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [`crates/harbor-app/src/workspace/palette.rs`](../../crates/harbor-app/src/workspace/palette.rs), [`crates/harbor-app-ui/src/palette.rs`](../../crates/harbor-app-ui/src/palette.rs), [`crates/harbor-app-ui/src/appearance/design_system.rs`](../../crates/harbor-app-ui/src/appearance/design_system.rs), [`crates/harbor-widget/src/widgets/text_label.rs`](../../crates/harbor-widget/src/widgets/text_label.rs), [`docs/app/commands.md`](../../docs/app/commands.md), [`docs/zh-CN/app/commands.md`](../../docs/zh-CN/app/commands.md), and settled conversation decisions (2026-12-23).

## Requirements

- **Subsequence fuzzy matching across both palette levels:**
  - Upgrade filtering in both `PaletteLevel::Commands` and the shared Named-Profile Chooser (`PaletteLevel::Profiles`) from case-insensitive substring `.contains()` matching to deterministic, case-insensitive Unicode subsequence matching.
  - Ignore whitespace characters in the query (for example, `"new tab"`, `"newtab"`, and `"nt"` all match `"New tab"`).
  - An empty or whitespace-only query returns the full catalog in its original order with no matched-character highlights (registry slice order for Commands; `ProfileId` `BTreeMap` order for Profiles).
  - Use a pure-Rust deterministic implementation without introducing new external crate dependencies.

- **Deterministic scoring and tie-breaking:**
  - Higher scores reward exact/prefix matches, word-boundary starts (string start or immediately following whitespace, `-`, `.`, `/`, or `_`), consecutive matched characters, and shorter/tighter spans over scattered gaps.
  - When two candidates produce the same score, break ties deterministically in order:
    1. Match against the primary display label/name over an ID-only match.
    2. Shorter target string.
    3. Original catalog order (registry slice order for Commands; `ProfileId` `BTreeMap` order for Profiles).

- **Matched-character highlighting:**
  - Highlight matched character spans using an appearance-resolved accent foreground color from `ProductTokens` across Dark, Light, and HighContrast presets (respecting active/inactive window states). Do not add bold font-weight rendering to `harbor-widget`'s text atlas.
  - Disabled rows (unavailable commands or rows rendered during a pending invocation) retain the muted disabled foreground across the whole row with no accent highlight and no reason text or tooltips, preserving [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md).
  - `PaletteLevel::Commands` continues hiding raw command IDs (`app.*`, `terminal.*`) as verified by [`palette_layout.rs`](../../crates/harbor-app-ui/src/workspace/tests/palette_layout.rs). Queries matching only `entry.id` (and not `entry.label`) still include and rank the command, rendering its `label` without highlights. When `label` matches, highlight the matched character spans in `label`.
  - `PaletteLevel::Profiles` renders both the profile `name` and stable `ProfileId`; highlight matched spans on whichever visible fields match.
  - Highlight span rendering must remain valid UTF-8 byte ranges under Unicode case folding and preserve grapheme-safe ellipsis truncation using measured glyph advances.

- **Preserved palette invariants:**
  - Preserve uniform row height, the five-row visible results viewport, rounded liquid-glass panel/selection presentation, right-aligned shortcut badges, IME composition isolation (preedit does not filter until committed; confirming a candidate does not invoke a command), `PopupSlot` single-slot exclusivity, identity-preserving profile reload (`publish_profiles`), and source-aware availability/focus without PTY leakage ([ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md)).

- **Documentation and quality gates:**
  - Update [`docs/app/commands.md`](../../docs/app/commands.md) and [`docs/zh-CN/app/commands.md`](../../docs/zh-CN/app/commands.md) to describe fuzzy subsequence matching, deterministic ranking, and matched-character highlighting for both the Command Palette and Named-Profile Chooser.
  - Add fuzzy-scoring, ranking, tie-breaking, and match-span highlighting unit tests, plus widget/UI tests covering highlight rendering and layout invariants.
  - Pass applicable repository quality gates listed in the Test Plan.

## Solution

Keep fuzzy matching and ranking application-owned inside `harbor-app`, keep visual span rendering generic inside `harbor-widget`'s `TextLabel` ([ADR 0064](../adr/0064-widget-and-application-component-ownership.md)), and resolve highlight foreground colors through `ProductTokens` ([ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)):

1. **Pure-Rust fuzzy matcher and ranking (`crates/harbor-app/src/workspace/palette.rs`):**
   - Evaluate non-empty, non-whitespace query characters as a case-insensitive Unicode subsequence against each candidate's primary display field (`label` or profile `name`) and ID field (`entry.id` or `ProfileId`).
   - Return match score and valid UTF-8 byte-range spans on the matched original string (safe when case folding expands or contracts byte lengths).
   - Rank matching candidates by descending score, then apply the deterministic tie-breaker chain (display-field match over ID-only match, shorter target string, original catalog order).
   - Keep `PaletteEntry` carrying the computed match spans for visible fields (`label` for Commands; `name` and `id` for Profiles). Empty or whitespace-only queries produce empty span lists and preserve original order.

2. **Generic highlighted text runs in `TextLabel` (`crates/harbor-widget/src/widgets/text_label.rs`):**
   - Add optional highlight byte ranges and highlight foreground color to `TextLabel` without any terminal or palette coupling ([ADR 0064](../adr/0064-widget-and-application-component-ownership.md)).
   - When no highlight ranges apply (or when the row is disabled), emit the existing single `Primitive::Text` run unchanged.
   - When highlight ranges apply, split each visible line into adjacent unhighlighted and highlighted `Primitive::Text` runs using `LabelGeometry` proportional grapheme advances so glyph positioning matches the single-run width, and clip/adjust highlight ranges cleanly under grapheme-safe ellipsis truncation.

3. **Appearance-aware palette row rendering (`crates/harbor-app-ui/src/palette.rs` and `design_system.rs`):**
   - Resolve the highlight foreground color from `ProductTokens` for Dark, Light, and HighContrast presets (including active/inactive window states and selected row state).
   - Pass match spans and the resolved accent color into `TextLabel` for enabled rows only; disabled rows keep muted disabled foreground across the whole row with no highlight ranges.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Fuzzy matching & ranking | `harbor-app::workspace::palette` → `harbor-app-ui::palette` | Raw query string, command registry slice or `profiles` `BTreeMap` | Deterministically ranked `PaletteEntry` items with valid UTF-8 byte-range match spans for visible fields (empty spans and original order for empty/whitespace-only query) |
| Highlighted text rendering | `harbor-app-ui::palette` → `harbor-widget::TextLabel` ([ADR 0064](../adr/0064-widget-and-application-component-ownership.md)) | Source text, base foreground, optional highlight byte ranges + highlight foreground, display mode (`Ellipsis` / `SingleLine`) | Adjacent `Primitive::Text` runs positioned via `LabelGeometry` proportional grapheme advances with grapheme-safe ellipsis clipping (unchanged single run when unhighlighted) |
| Appearance token resolution | `harbor-app-ui::palette` → `ProductTokens` ([ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)) | `ResolvedAppearance` (preset, active/inactive window state), row selection/disabled state | Accessible accent highlight foreground for enabled rows; muted disabled foreground without highlight for disabled rows |

## End-to-End Tests

### Command Palette fuzzy subsequence matching, ranking, and empty/whitespace restoration
- **Given:** The Command Palette is open on `PaletteLevel::Commands` with the built-in command catalog.
- **When:** The user types a subsequence query with and without whitespace (such as `"nt"`, `"newtab"`, or `"new tab"`), then clears the query or enters only whitespace.
- **Then:** Matching commands appear ranked ahead of looser scattered matches (prefix, word-boundary, consecutive, and tighter spans score higher); equal-score ties resolve deterministically by label match over ID-only match, shorter target string, then registry order; clearing or entering whitespace-only restores the full catalog in original order with no highlights.

### Matched-character highlighting, ID-only fallback, and disabled-row muting
- **Given:** The Command Palette is open with both available and unavailable commands (for example, `app.next-tab` with a single tab).
- **When:** The user enters a query matching a command's `label`, a query matching only a command's raw `id` (not its `label`), and a query matching an unavailable command.
- **Then:** Matched characters in enabled command `label`s render in the appearance-resolved accent foreground; ID-only matches include and rank the command without displaying the raw ID or highlighting unrelated characters in `label`; disabled rows (unavailable commands or pending execution) render entirely in the muted disabled foreground with no accent highlight and no reason text or tooltip.

### Named-Profile Chooser fuzzy matching, dual-field highlighting, and reload identity
- **Given:** Multiple named profiles are loaded and the user opens `PaletteLevel::Profiles`.
- **When:** The user filters by fuzzy subsequence matching profile `name`, `ProfileId`, or both, and a configuration reload updates or removes profiles via `publish_profiles`.
- **Then:** Results are ranked deterministically with matched spans highlighted on whichever visible fields (`name` and/or `id`) match; reloads preserve selected profile identity rather than reinterpreting a stale list index as a different profile; empty/whitespace-only query restores `BTreeMap` order with no highlights.

### Grapheme-safe ellipsis truncation, Unicode case folding, and appearance presets
- **Given:** A palette row contains multi-byte Unicode or characters whose case folding changes length, rendered at a width requiring ellipsis truncation, under Dark, Light, and HighContrast presets (active and inactive window states).
- **When:** A fuzzy query matches characters before, spanning, and past the truncation boundary.
- **Then:** No panic or invalid UTF-8 slice occurs; matched characters inside the kept prefix stay aligned at `LabelGeometry` proportional advances with no drift; matched characters dropped past the ellipsis are clipped cleanly; and highlight foreground colors come from `ProductTokens` for each preset while preserving uniform row height and the five-row viewport.

## Decisions

- **Choice:** Apply fuzzy matching, deterministic ranking, and matched-character highlighting to both `PaletteLevel::Commands` and `PaletteLevel::Profiles`.
  - **Reason/source:** Settled user decision (2026-12-23); both levels share the same palette state and UI presentation ([`palette.rs`](../../crates/harbor-app/src/workspace/palette.rs), [`palette.rs`](../../crates/harbor-app-ui/src/palette.rs)).
- **Choice:** Highlight matched characters with an appearance-resolved accent foreground color from `ProductTokens` (Dark/Light/HighContrast), leaving disabled rows muted with no accent highlight and no bold font-weight atlas changes.
  - **Reason/source:** Settled user decision (2026-12-23); `harbor-widget`'s text atlas currently supports single weight + color, keeping changes minimal and aligned with [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md) and [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md).
- **Choice:** Use pure-Rust, case-insensitive Unicode subsequence matching ignoring query whitespace, with empty/whitespace-only queries returning the full catalog in original order without highlights.
  - **Reason/source:** Settled user decision (2026-12-23); supports natural keyboard queries (`"new tab"`, `"nt"`) without adding external dependencies.
- **Choice:** Rank by prefix/word-boundary/consecutive/tightness rewards with deterministic tie-breakers (primary display field over ID-only, shorter target string, original catalog order), and keep raw command IDs hidden in `PaletteLevel::Commands`.
  - **Reason/source:** Settled user decision (2026-12-23) and existing layout contract in [`palette_layout.rs`](../../crates/harbor-app-ui/src/workspace/tests/palette_layout.rs).
- **Choice:** Add generic optional highlight byte ranges to `harbor-widget::TextLabel` rather than building a palette-specific text renderer.
  - **Reason/source:** [ADR 0064](../adr/0064-widget-and-application-component-ownership.md) (reusable mechanism in `harbor-widget`; palette policy and matching remain application-owned).

## Test Plan

- **Fuzzy matcher unit tests (`harbor-app`):** subsequence hit/miss, whitespace ignoring, empty/whitespace-only queries, case-insensitive Unicode matching (including case-folding byte-length safety), prefix vs word-boundary vs consecutive vs scattered gap ordering, tie-breakers (display match over ID-only, shorter string, catalog order), and valid UTF-8 match span invariants.
- **`TextLabel` unit tests (`harbor-widget`):** unhighlighted single-run fast path, adjacent highlighted/unhighlighted `Primitive::Text` run ordering and proportional advance positioning, overlapping/adjacent/unsorted/empty span normalization, and grapheme-safe ellipsis truncation.
- **Palette UI tests (`harbor-app-ui`):** update/extend `palette_commands`, `palette_layout`, `palette_input`, and profile chooser tests to verify fuzzy filtering, ranking, label-only command highlighting (no `app.*`/`terminal.*` leakage), ID-only match unhighlighted label, disabled-row muted foreground, dual-field profile highlighting, Dark/Light/HighContrast accent resolution, uniform row height, and IME isolation.
- **Documentation updates:** update [`docs/app/commands.md`](../../docs/app/commands.md) and [`docs/zh-CN/app/commands.md`](../../docs/zh-CN/app/commands.md) to reflect delivered behavior.
- **Quality gates:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `python scripts/check_docs.py`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`

## Out of Scope

- Configurable command snippets or arbitrary scripting runtime (split out and deferred to GitHub Issue #350).
- Adding bold font-weight rendering or multi-weight text atlases to `harbor-widget`.
- Exposing raw command IDs (`app.*`, `terminal.*`) inside Command Palette rows.
- Changing shortcut dispatch, `PopupSlot` single-slot exclusivity, IME composition isolation, or the separate Windows desktop acceptance matrix (`E1`–`E9`) tracked in [`0030-command-palette.md`](./0030-command-palette.md).
- Adding background highlight pills (`Quad`) behind individual matched characters.
