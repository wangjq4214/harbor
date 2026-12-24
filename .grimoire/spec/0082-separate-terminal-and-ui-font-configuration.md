# Separate Terminal and UI Font Configuration

**Spec ID:** 0082
**Status:** Draft
**Date:** 2026-12-24
**Sources:** [Issue #289](https://github.com/wangjq4214/harbor/issues/289), [ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0142](../adr/0142-independent-terminal-and-ui-font-fallback-chains.md)

## Requirements

1. **Backward-compatible TOML schema:**
   - Top-level `[font]` configures terminal grid rendering:
     - `family`: optional nonempty trimmed string without NUL; default omitted (`None`, system monospace primary).
     - `size`: finite number inclusive `6..=144`; default `24.0`.
     - `fallback`: optional array of nonempty trimmed strings without NUL; default `[]`.
   - Sub-table `[font.ui]` configures application UI / chrome (tab rail, command palette, search bar, notifications, popups):
     - `family`: optional nonempty trimmed string without NUL; default omitted (`None`, OS system UI primary).
     - `size`: finite number inclusive `8..=32` logical dp; default `14.0` (raised from `12.0`).
     - `fallback`: optional array of nonempty trimmed strings without NUL; default `[]`.
   - Existing configurations containing only `[font].family` and/or `[font].size` continue to parse and behave identically for terminal rendering while applying `[font.ui]` defaults.
   - Omitting `[font.ui].family` while setting `[font.ui].fallback` retains the OS default UI primary face and appends only the configured fallback chain.

2. **Ordered glyph fallback and isolation:**
   - Both terminal and UI `FontBook` instances resolve glyphs in order: configured primary family (or OS monospace for terminal / OS UI font for UI when `family` is `None`) → configured `fallback` families in declared order → DirectWrite system fallback (`IDWriteFontFallback::MapCharacters`).
   - Duplicate family names within `fallback` (or duplicating `family`) are deduplicated preserving first-seen order.
   - Terminal and UI `FontBook` instances are strictly isolated: configuring `family`, `size`, or `fallback` on one surface never affects face selection, metrics, or fallback lookup on the other.

3. **Validation and diagnostics (startup vs. reload):**
   - Syntax, type, shape, and range violations (non-table `[font.ui]`, non-array `fallback`, empty/whitespace or NUL string in `family` or `fallback`, non-finite or out-of-range `size`) are configuration errors:
     - At startup, each invalid field recovers independently to its default with an error diagnostic (a non-table `[font]` or `[font.ui]` restores that table's defaults).
     - On manual or watched reload, any such error rejects the entire candidate atomically and retains the previously accepted configuration.
   - Unavailable/uninstalled font family names in `family` or `fallback` are skipped with a warning diagnostic at both startup and reload; loading continues to the next fallback entry and then DirectWrite system fallback without failing startup or rejecting reload.
   - Unknown keys inside `[font]` or `[font.ui]` emit warnings and are ignored, consistent with `docs/app/configuration.md`.

4. **Independent atomic live reload without shell restart:**
   - Live configuration updates propagate both terminal and UI font settings from `harbor-server` to clients via `harbor-ipc` (`ConfigUpdateDto`).
   - Reloading terminal font settings updates terminal `FontBook`/atlas and grid metrics/PTY resize without restarting running shells or clearing buffers (retaining ADR 0059 resize and compensation behavior).
   - Reloading UI font settings rebuilds the widget `FontBook` / `WidgetTextAtlas`, updates `Runtime` `TextMetrics`, invalidates cached text runs, and triggers UI re-layout; the terminal viewport resizes only via normal layout bounds if chrome dimensions change, without restarting shells.
   - If only one surface's font settings change, the other surface's font resources remain untouched.

5. **UI layout safety across `8..=32` dp:**
   - Tab rail, command palette, search bar, notifications, and popups derive text layout and heights cleanly across `[font.ui].size` values in `8..=32` dp, including the new `14.0` dp default, without crashing, panicking, or leaving unreadable overlapping text.

6. **Documentation synchronization:**
   - Update `docs/app/configuration.md`, its Chinese mirror `docs/zh-CN/app/configuration.md` (per ADR 0120), and `config.example.toml` to document `[font].fallback`, `[font.ui].*`, the `14.0` dp UI default, `8..=32` dp range, warning vs. error semantics, and live-reload behavior.

## Solution

Reuse a single ordered-fallback loading pipeline in `harbor-text` (`DwriteState` + `FontBook`) parameterized by primary-selection mode (system monospace vs. system UI), requested `family`, `size`, and ordered `fallback` list. Keep two separate configuration structs (`FontSettings` for terminal and UI font settings with their own defaults/ranges) in `harbor-config`, carry both across `harbor-ipc`'s `ConfigUpdateDto`, and wire atomic replacement independently on the client: terminal font updates go through the existing shared terminal render resources path, while UI font updates replace the shared `WidgetTextAtlas` and `TextMetrics` owned by `harbor-widget`'s `Runtime` / `FrameEncoder`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Config schema & parser | `harbor-config` → `harbor-server`, `harbor-app`, `harbor-text` | TOML `[font]` and optional `[font.ui]` tables | Validated terminal (`family`, `size` `6..=144`, `fallback`) and UI (`family`, `size` `8..=32` default `14.0`, `fallback`) settings with typed error vs. warning diagnostics |
| Reload transport | `harbor-server` → `harbor-ipc` (`ConfigUpdateDto`) → `harbor-app` | Accepted reload candidate on server | Complete terminal and UI font settings payload (family, size, fallback) for client-side live application |
| Font resolution & atlas backend | `harbor-config` → `harbor-text` (`FontBook` / `DwriteState`) | Primary mode (terminal monospace or OS UI), optional `family`, `size`, ordered deduplicated `fallback` | Isolated `FontBook` resolving `primary → fallback[] → IDWriteFontFallback::MapCharacters`, `FontMetrics`, and per-family selection/fallback warnings |
| Widget UI text runtime | `harbor-text` → `harbor-widget` (`Runtime` / `FrameEncoder` / `WidgetTextAtlas`) → `harbor-app-ui` | Prepared `FontBook` for `[font.ui]` | Atomic swap of shared `WidgetTextAtlas`, updated `TextMetrics`, cache invalidation, and re-layout across root and child runtimes without recreating shells |

## End-to-End Tests

### Backward compatibility with existing `[font]` config
- **Given:** A `config.toml` specifying only `[font]` with `family = "Consolas"` and `size = 16`.
- **When:** Harbor starts and loads configuration.
- **Then:** Terminal rendering uses `Consolas` at `16.0` with empty fallback; UI chrome uses the OS default UI primary face at `14.0` dp with empty fallback; no error diagnostics are emitted.

### Terminal ordered fallback chain
- **Given:** `[font]` sets `family`, and `fallback = ["FontA", "FontB"]` where a test glyph is absent in the primary face and present in both `FontA` and `FontB`.
- **When:** Harbor resolves and renders the glyph in a terminal cell.
- **Then:** `FontA` is selected before `FontB` and before DirectWrite system fallback.

### UI keeps system primary while adding fallback icons
- **Given:** `[font.ui]` omits `family` and sets `fallback = ["Symbols Nerd Font"]` (or an installed symbol/CJK test font).
- **When:** Harbor renders a tab title containing ordinary ASCII text plus a glyph missing from the OS UI font.
- **Then:** Ordinary text renders with the OS default UI primary font at `14.0` dp, and the missing glyph resolves from the configured UI fallback font without altering terminal font resolution.

### UI custom family and size configuration
- **Given:** `[font.ui]` sets a custom installed `family` and `size = 18`.
- **When:** Harbor starts or reloads configuration.
- **Then:** UI chrome renders with the custom family and `TextMetrics` derived from `18.0` dp, while the terminal grid keeps its own configured family, size, and fallback chain.

### Unavailable font family warns and falls through
- **Given:** `[font].family` or `[font.ui].fallback` includes `"__HarborNonexistentFont__"` followed by a valid installed fallback family.
- **When:** Harbor starts or performs a live reload.
- **Then:** A warning diagnostic names the unavailable font family, startup/reload succeeds, and glyph resolution skips the missing entry to use the next available fallback or DirectWrite system fallback.

### Atomic reload rejection on invalid config
- **Given:** Active accepted `[font]` and `[font.ui]` settings.
- **When:** A manual or watched reload submits a candidate with `[font.ui].size = 40` (out of `8..=32`), `[font.ui].size = 6`, empty string in `fallback`, or non-array `fallback`.
- **Then:** The entire reload candidate is rejected with an error diagnostic, and both terminal and UI continue using the previously accepted settings.

### Isolated live reload without shell restart
- **Given:** A running shell session with active output history.
- **When:** The user reloads after changing only `[font.ui]` (family, size, or fallback), and separately after changing only `[font].fallback`.
- **Then:** Only the changed surface rebuilds its `FontBook`/atlas and updates rendering; the running shell PID and buffer remain alive across both reloads (with terminal viewport adjusting only if UI chrome height changed).

## Decisions

- **Choice:** Keep top-level `[font]` as the terminal table and add `[font.ui]` as a sub-table.
  - **Reason/source:** Preserves full backward compatibility with existing configs without duplicate `[font.terminal]` aliases ([ADR 0142](../adr/0142-independent-terminal-and-ui-font-fallback-chains.md)).
- **Choice:** Default `[font.ui].family` to `None` (OS system UI font), allow `fallback` independently, set `[font.ui].size` range to `8..=32` dp, and raise the default from `12.0` to `14.0` dp.
  - **Reason/source:** Keeps OS UI typography as the zero-config default, enables Nerd Font/CJK fallback in chrome without replacing the UI primary face, and improves default readability while bounding extreme layout distortion ([ADR 0142](../adr/0142-independent-terminal-and-ui-font-fallback-chains.md)).
- **Choice:** Treat syntax/type/shape/range issues as strict errors (rejecting reload atomically) and uninstalled font family names as warnings (skipping to the next fallback).
  - **Reason/source:** Preserves atomic reload guarantees from [ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md) while allowing portable cross-machine fallback lists ([ADR 0142](../adr/0142-independent-terminal-and-ui-font-fallback-chains.md)).
- **Choice (explicit assumption):** Deduplicate repeated family names in `fallback` (and entries matching `family`) preserving first-seen order.
  - **Reason/source:** Low-risk reversible normalization preventing redundant DirectWrite lookups while keeping declared precedence intact.

## Test Plan

- **Unit & codec tests:**
  - `harbor-config`: parsing, defaults (`14.0` dp UI default, `24.0` terminal default), boundary range tests (`[font].size` `6..=144`, `[font.ui].size` `8..=32`), empty/whitespace/NUL rejection, duplicate fallback deduplication, backward compatibility, startup recovery vs. strict reload rejection, unknown-key warnings.
  - `harbor-ipc`: `ConfigUpdateDto` serialization/deserialization round-trips carrying both terminal and UI font settings.
  - `harbor-text`: ordered fallback resolution (`primary → fallback[] → system`), uninstalled family warning and fallthrough, strict terminal-vs-UI `FontBook` isolation, and deduplication behavior.
  - `harbor-widget` & `harbor-app`: atomic `WidgetTextAtlas` / `TextMetrics` swap, child runtime inheritance/updates, cache invalidation, and live reload routing without restarting running shells.
- **GPU font & UI layout tests:**
  - Run `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1` to verify glyph rasterization and UI chrome rendering across `[font.ui].size` including `8`, `14`, and `32` dp.
- **Local quality gate:**
  - Run `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (including `check_docs.py` for English/Chinese doc parity).
- **Manual Windows verification:**
  - Verify CJK + Nerd Font fallback in both terminal cells and tab titles (with `[font.ui].family` omitted and set), verify live reload of `[font.ui].size` and `[font].fallback` with an active shell, and inspect tab rail, command palette, search bar, notifications, and popups at `14.0` dp default and extremes (`8` / `32` dp).

## Out of Scope

- Font ligatures and stylistic sets (tracked in #273).
- Loading arbitrary raw font-file paths.
- Per-profile font overrides.
