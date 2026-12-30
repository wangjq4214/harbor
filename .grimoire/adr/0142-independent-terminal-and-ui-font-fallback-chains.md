# Independent Terminal and UI Font Fallback Chains

**Status:** Active
**Date:** 2026-12-24
**Applies to:** `crates/harbor-config/src/lib.rs`, `crates/harbor-config/src/parse.rs`, `crates/harbor-config/src/parse/sections.rs`, `crates/harbor-text/src/font.rs`, `crates/harbor-text/src/backend/dwrite.rs`, `crates/harbor-text/src/backend/dwrite/`, `crates/harbor-widget/src/runtime/`
**Enforced by:** `crates/harbor-config/tests/live_candidates.rs`, `crates/harbor-text/src/backend/dwrite/tests.rs`, `crates/harbor-widget/src/runtime/layout_resources_tests.rs`
**Revisit when:** Font ligatures, custom font-file loading, or per-profile font overrides are introduced.
**Supersedes in part:** [ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md) (replaces the terminal-only font restriction with independent `[font]` terminal and `[font.ui]` UI chrome font family, size, and ordered fallback-chain configuration and live reload).
**Note (2026-12-30):** DirectWrite fallback discovery, face registration, and glyph resolution moved into `crates/harbor-text/src/backend/dwrite/{discovery,registry,resolver}.rs`, and `[font]`/`[font.ui]`/fallback parsing moved into `crates/harbor-config/src/parse/sections.rs` with unchanged ordered fallback behavior.

## Context

Previously, `config.toml` exposed only `[font]` with a single `family: Option<String>` and `size: f32` for terminal rendering (`crates/harbor-config/src/lib.rs`, `crates/harbor-config/src/parse.rs`). Application UI / chrome rendering called `load_system_ui_fonts()` (`crates/harbor-text/src/font.rs`) with a hardcoded `DEFAULT_UI_FONT_SIZE = 12.0` dp and the OS default UI face, and DirectWrite missing-glyph resolution (`crates/harbor-text/src/backend/dwrite.rs`) jumped directly from a single primary face to `IDWriteFontFallback::MapCharacters`.

This created two practical gaps:

- Users could not declare an ordered fallback chain (for example, Nerd Font symbols or preferred CJK fonts) for either terminal grid cells or UI surfaces such as tab titles containing shell-prompt icons.
- The fixed `12.0` dp UI font size appeared too small on some displays, while users still expect the OS system UI font to remain the zero-config default.

Alternatives considered:

- **Introducing `[font.terminal]` alongside `[font.ui]`:** rejected in favor of keeping top-level `[font]` as the terminal table so existing configurations stay directly canonical without duplicating aliases.
- **Keeping `[font.ui]` fixed at `12.0` dp without a `size` knob:** rejected because users experience readability issues at `12.0` dp on some displays; raising the default to `14.0` dp with a bounded `8..=32` dp range addresses both defaults and user scaling.
- **Rejecting live reload on uninstalled font family names:** rejected because fallback chains are frequently shared across machines with different installed fonts; treating unavailable families as warnings preserves portability while keeping syntax, type, shape, and range errors strictly rejected.

## Decision

- **Backward-compatible `[font]` and `[font.ui]` schema:**
  - Top-level `[font]` remains the terminal font table: `family: Option<String>` (default `None` = system monospace), `size: f32` (finite `6..=144`, default `24.0`), and `fallback: Vec<String>` (default `[]`). Existing `[font]` configurations remain valid without changes.
  - Sub-table `[font.ui]` configures application UI / chrome fonts (tab rail, command palette, search bar, notifications, popups): `family: Option<String>` (default `None` = OS system UI font), `size: f32` (finite `8..=32` logical dp, default `14.0`, increased from `12.0`), and `fallback: Vec<String>` (default `[]`).
  - Leaving `[font.ui]` omitted preserves the OS default UI primary face; specifying only `[font.ui].fallback` augments missing glyphs without replacing the system UI primary font.
- **Shared ordered resolution with strict isolation:**
  - Both terminal and UI `FontBook` instances resolve missing glyphs in strict order: configured primary family (or OS monospace for terminal / OS UI font for UI when `None`) → configured `fallback` entries in declared order → DirectWrite system fallback (`IDWriteFontFallback::MapCharacters`).
  - Duplicate family names within `fallback` (or duplicating `family`) are deduplicated preserving first-seen order.
  - Terminal and UI `FontBook` instances remain strictly isolated so changes in one surface never leak faces, metrics, or fallback chains into the other.
- **Syntax/range errors vs. unavailable font warnings:**
  - Syntax, type, shape, and range errors (non-table `[font.ui]`, non-array `fallback`, empty/whitespace or NUL strings in `family` or `fallback`, non-finite or out-of-range `size`) are configuration errors: startup recovers the invalid field to its default with an error diagnostic, and manual/watched reload rejects the entire candidate atomically (preserving [ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md)).
  - Unavailable/uninstalled font family names in `family` or `fallback` are skipped with a warning diagnostic; startup and live reload still succeed and continue to the next fallback entry and then DirectWrite system fallback.
- **Independent atomic live reload without shell restart:**
  - Accepted live reloads update terminal and UI font resources independently without restarting running shells or clearing buffers.
  - Terminal font changes rebuild terminal `FontBook`/atlas resources and drive grid metrics / PTY resize (preserving [ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md) resize and compensation rules).
  - UI font changes rebuild widget `FontBook`, `WidgetTextAtlas`, and `TextMetrics` and trigger UI re-layout; the terminal viewport adjusts only through ordinary layout resize if chrome bounds change.
  - `harbor-ipc` `ConfigUpdateDto` forwards both terminal and UI font settings so server-authoritative reload updates clients consistently ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)).
- **Explicit exclusions:** Font ligatures and stylistic sets (tracked separately in #273), raw font-file path loading, and per-profile font overrides remain out of scope.

## Consequences

- Existing `[font]` configurations continue to work unchanged, while users can independently tune terminal and UI fonts, sizes, and fallback chains (including UI-only Nerd Font fallback over the OS default UI face).
- Raising the default UI font size from `12.0` to `14.0` dp intentionally alters default UI density and requires layout verification across `8..=32` dp in tab rail, command palette, search bar, notifications, and popups.
- Cross-machine `fallback` lists degrade gracefully with warnings instead of failing reload when a font is missing on one host.
- Terminal and UI text rendering share one ordered fallback resolution pipeline while keeping separate `FontBook` and atlas lifetimes.
