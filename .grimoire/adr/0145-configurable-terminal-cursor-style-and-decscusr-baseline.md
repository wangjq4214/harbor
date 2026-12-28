# Configurable Terminal Cursor Style and DECSCUSR Baseline Policy

**Status:** Active
**Date:** 2026-12-25
**Applies to:** `crates/harbor-config/src/lib.rs`, `crates/harbor-terminal/src/screen/cursor.rs`, `crates/harbor-terminal/src/render/cursor.rs`, `crates/harbor-ipc/src/protocol/session.rs`
**Enforced by:** `crates/harbor-terminal/src/terminal/tests/appearance.rs`, `crates/harbor-config/tests/live_candidates.rs`, `crates/harbor-ipc/src/protocol/tests.rs`
**Revisit when:** Cursor styling adds custom unfocused colors, configurable blink rates, or per-profile overrides.
**Extends:** [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md), [ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md), [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0141](./0141-harbor-terminal-layered-external-api-design.md)

## Context

GitHub Issue [#378](https://github.com/wangjq4214/harbor/issues/378) (parent tracker [#275](https://github.com/wangjq4214/harbor/issues/275)) asks for user-configurable default terminal cursor shape, blinking behavior, and optional unfocused cursor styling in `config.toml`, with clean precedence and reset semantics alongside application-emitted `DECSCUSR` escape sequences.

Existing repository boundaries shape the design:

1. **Terminal-vs-chrome separation:** [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md) keeps `[appearance]` strictly scoped to application chrome presets and accessibility fallbacks, separate from terminal rendering settings.
2. **Existing cursor engine and renderer:** `harbor-terminal` already defines `CursorShape` (`Block`, `Underline`, `Bar`), `CursorStyleArg` (`DECSCUSR` 1–6), `CursorState`, `CursorBlinkState`, and the wgpu `Cursor` renderer, but `TerminalOptions` / `TerminalBuilder` and `harbor-config::Settings` do not expose cursor defaults. Terminals always start with hardcoded `Block` + blinking `true`, and `crates/harbor-terminal/src/parser/handlers.rs` currently uses `params.get_or(0, 1)`, treating omitted-parameter `CSI SP q` as `1` rather than reset-to-default (`0`).
3. **Baseline + override reload precedent:** [ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md) and [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md) establish independent-field fallback on startup, strict complete-candidate atomic validation on manual/watched reload, and a baseline-plus-override model for terminal colors (OSC 10/11/12 and OSC 4) where reloads advance the reset baseline while preserving active app overrides.
4. **Client-server boundary:** Under [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), `harbor-server` owns authoritative `harbor-terminal` session state and configuration reloading, while `harbor` owns wgpu rendering and window focus state. `harbor-ipc` is currently at `PROTOCOL_VERSION = 23`.

## Decision

1. **Independent top-level `[cursor]` TOML table:**
   - Add `cursor: CursorSettings` to `harbor-config::Settings` under a dedicated `[cursor]` table, keeping `[appearance]` strictly chrome-only per [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md):
     - `shape`: `"block"` | `"underline"` | `"bar"` (default `"block"`).
     - `blink`: `bool` (default `true`).
     - `unfocused`: `"hidden"` | `"hollow"` (default `"hidden"`, preserving existing unfocused-hidden behavior until opted in).
   - Reject unknown keys as configuration errors. Use independent-field fallback with diagnostics at startup, and strict complete-candidate atomic validation on manual and watched live reload ([ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md)).

2. **Baseline + override `DECSCUSR`, `RIS`, and live-reload semantics:**
   - Mirror the existing `DefaultColors` (OSC 10/11/12) baseline-plus-override model: each buffer tracks the configured default `(shape, blink)` baseline separately from any explicit `DECSCUSR 1–6` override.
   - New sessions initialize from the configured `(shape, blink)` baseline with no active override.
   - `DECSCUSR 1..=6` (`CSI 1..=6 SP q`) installs an explicit application/shell override.
   - Both `DECSCUSR 0` (`CSI 0 SP q`) and omitted-parameter `DECSCUSR` (`CSI SP q`) clear the explicit override and restore the user's configured default `(shape, blink)`.
   - `RIS` (`ESC c`) clears any `DECSCUSR` override and restores the user's configured default `(shape, blink)`.
   - Live configuration reload updates the configured default baseline across active and saved/parked primary and alternate buffers: buffers without an active `DECSCUSR 1–6` override immediately adopt the new baseline, while buffers with an active `DECSCUSR 1–6` override preserve it until `DECSCUSR 0` or `RIS`.
   - `DECRQSS` (`DCS $ q SP q ST`) reports the canonical `1..=6` parameter for the currently effective `(shape, blink)`.

3. **Client-side unfocused cursor rendering and `harbor-ipc` v24 sync:**
   - Bump `harbor-ipc` `PROTOCOL_VERSION` from `23` to `24` and carry `cursor: CursorSettings` inside `ConfigUpdateDto` so clients receive live `[cursor]` updates without restart (aligning with the upcoming Settings UI in [#355](https://github.com/wangjq4214/harbor/issues/355)).
   - Render `UnfocusedCursorStyle::Hidden` as hidden (existing behavior) and `UnfocusedCursorStyle::Hollow` as a steady, non-blinking hollow outline rectangle when `!preedit_active && snap.cursor_visible` and the cursor is in bounds, without scheduling blink wakeups for unfocused panes.

## Alternatives Rejected

- **Placing cursor options inside `[appearance]`:** Rejected because [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md) separates application chrome appearance from terminal rendering preferences.
- **Force-overwriting active `DECSCUSR 1–6` overrides on live config reload:** Rejected because it would unexpectedly clobber TUI/shell cursor modes (e.g., modal editors) and diverges from Harbor's existing OSC 10/11/12 baseline-plus-override reload contract.
- **Defaulting `unfocused` to `"hollow"` or omitting unfocused styling:** Rejected to stay backward-compatible with existing unfocused-hidden behavior while giving multi-pane users an opt-in hollow cursor indicator.

## Consequences

- Users can configure default cursor `shape`, `blink`, and `unfocused` style in `config.toml` and reload changes atomically without restarting shells or losing active TUI `DECSCUSR` modes.
- `CSI SP q` and `CSI 0 SP q` now both faithfully reset to the user's configured default instead of hardcoding blinking block.
- `harbor-ipc` `PROTOCOL_VERSION` bumps from `23` to `24`, requiring matching `harbor` and `harbor-server` builds.
- Unfocused hollow cursors stay strictly steady and avoid unnecessary idle blink redraw wakeups across background panes.
