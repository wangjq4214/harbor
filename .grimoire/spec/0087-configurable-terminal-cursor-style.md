# Configurable Terminal Cursor Style

**Spec ID:** 0087
**Status:** Draft
**Date:** 2026-12-25
**Sources:** [Issue #378](https://github.com/wangjq4214/harbor/issues/378), [Issue #275](https://github.com/wangjq4214/harbor/issues/275), [Issue #355](https://github.com/wangjq4214/harbor/issues/355), User clarification conversation (2026-12-25), [ADR 0145](../adr/0145-configurable-terminal-cursor-style-and-decscusr-baseline.md), [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0141](../adr/0141-harbor-terminal-layered-external-api-design.md)

## Requirements

1. **Independent `[cursor]` TOML configuration and validation:**
   - Add `cursor: CursorSettings` to `harbor-config::Settings` under a dedicated top-level `[cursor]` table, keeping `[appearance]` strictly application-chrome-only ([ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0145](../adr/0145-configurable-terminal-cursor-style-and-decscusr-baseline.md)).
   - Supported fields and defaults:
     - `shape`: `"block"` | `"underline"` | `"bar"` (default `"block"`).
     - `blink`: `bool` (default `true`).
     - `unfocused`: `"hidden"` | `"hollow"` (default `"hidden"`, preserving existing unfocused-hidden behavior until opted in).
   - Reject unknown keys under `[cursor]` as configuration errors.
   - At startup, recover invalid `[cursor]` fields independently to their defaults while emitting diagnostics.
   - On manual and watched live reload, validate `[cursor]` strictly as part of the complete candidate; any invalid key, type, or enum value rejects the entire candidate atomically without mutating active sessions or client rendering state ([ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md)).

2. **`TerminalOptions` / `TerminalBuilder` and live-reload integration:**
   - Extend `TerminalOptions` and `TerminalBuilder` in [crates/harbor-terminal/src/lib.rs](../../crates/harbor-terminal/src/lib.rs) so sessions can be constructed with configured default cursor `(shape, blink)` without post-creation ordering traps (matching [ADR 0141](../adr/0141-harbor-terminal-layered-external-api-design.md)).
   - Wire configured `[cursor]` defaults when `harbor-server` spawns new sessions in [crates/harbor-server/src/workspace/session.rs](../../crates/harbor-server/src/workspace/session.rs).
   - Propagate live-reloaded `[cursor]` baseline changes through `harbor-terminal`'s configuration update path (`apply_configuration` / `ConfigurationResize` in [crates/harbor-terminal/src/configuration.rs](../../crates/harbor-terminal/src/configuration.rs)) and `ServerWorkspace::apply_settings` in [crates/harbor-server/src/workspace/commands.rs](../../crates/harbor-server/src/workspace/commands.rs).

3. **`DECSCUSR`, reset, buffer, `DECRQSS`, and blink scheduling semantics:**
   - Mirror the `DefaultColors` (OSC 10/11/12) baseline-plus-override model inside `CursorState` / `CursorEngine` ([crates/harbor-terminal/src/screen/cursor.rs](../../crates/harbor-terminal/src/screen/cursor.rs)):
     - Store the configured default `(shape, blink)` baseline separately from an optional explicit `DECSCUSR 1..=6` override.
     - Startup initializes each session with the configured baseline and no active override.
     - `DECSCUSR 1..=6` (`CSI 1..=6 SP q`) installs an explicit override:
       - `1`: blinking block
       - `2`: steady block
       - `3`: blinking underline
       - `4`: steady underline
       - `5`: blinking bar
       - `6`: steady bar
     - Both `DECSCUSR 0` (`CSI 0 SP q`) and omitted-parameter `DECSCUSR` (`CSI SP q`) clear any explicit override and restore the user's configured default `(shape, blink)` (fixing the current `params.get_or(0, 1)` call in [crates/harbor-terminal/src/parser/handlers.rs](../../crates/harbor-terminal/src/parser/handlers.rs) that maps omitted `Ps` to `1`).
     - `RIS` (`ESC c` / `Screen::reset_display`) clears any explicit override and restores the user's configured default `(shape, blink)`.
     - *(Explicit assumption)* `DECSTR` (`CSI ! p` / `Screen::soft_reset` → `CursorEngine::reset`) preserves cursor style, matching current repository behavior.
     - Live configuration reload updates the configured default baseline across active and saved/parked primary and alternate buffers: buffers without an active `DECSCUSR 1..=6` override immediately adopt the new baseline, while buffers with an active `DECSCUSR 1..=6` override preserve it until `DECSCUSR 0` or `RIS`.
     - `DECRQSS` (`DCS $ q SP q ST`) reports the canonical `1..=6` parameter matching the currently effective `(shape, blink)`.
     - `frame_demand` blink scheduling reflects the effective `blink` state (e.g., steady configured default or steady `DECSCUSR` override omits idle blink deadlines; unfocused panes do not schedule blink wakeups).

4. **Unfocused cursor rendering and `harbor-ipc` v24 synchronization:**
   - Bump `harbor-ipc` `PROTOCOL_VERSION` from `23` to `24` ([crates/harbor-ipc/src/lib.rs](../../crates/harbor-ipc/src/lib.rs)) and add `cursor: CursorSettings` to `ConfigUpdateDto` ([crates/harbor-ipc/src/protocol/session.rs](../../crates/harbor-ipc/src/protocol/session.rs)) so `harbor` receives initial and hot-reloaded cursor settings (including `unfocused`) without restart and stays aligned with Settings UI [#355](https://github.com/wangjq4214/harbor/issues/355).
   - Update `harbor-terminal::render::Cursor` ([crates/harbor-terminal/src/render/cursor.rs](../../crates/harbor-terminal/src/render/cursor.rs)) and its `harbor-app` caller so:
     - When focused: render the effective cursor shape (`Block`, `Underline`, `Bar`) with blink gating as before.
     - When unfocused and `unfocused = "hidden"` (default): render nothing (existing behavior).
     - When unfocused and `unfocused = "hollow"`: render a steady (non-blinking) hollow outline rectangle whenever `!preedit_active && snap.cursor_visible` and the cursor is in bounds, without scheduling blink wakeups for unfocused panes.
     - *(Explicit assumption)* The hollow outline uses the active cursor color (`palette.cursor`), draws a crisp 1–2 px stroke framing the cell span (respecting wide-cell span for `Block` / `Underline` and single-cell span for `Bar`, or the full cell box outline), and never blinks.

5. **Documentation and verification gates:**
   - *(Explicit assumption)* Document the new `[cursor]` options in both English and Simplified Chinese configuration docs (`docs/app/configuration.md` and `docs/zh-CN/app/configuration.md`, per [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)), plus `config.example.toml` if present.
   - Pass all Issue [#378](https://github.com/wangjq4214/harbor/issues/378) verification checks listed in Test Plan below.

## Solution

Add `CursorSettings`, `CursorShapeSetting` (or config-layer shape enum), and `UnfocusedCursorStyle` to `harbor-config`, parsed from an independent `[cursor]` table with unknown-key rejection, startup independent-field fallback, and strict reload candidate validation.

In `harbor-terminal`, separate configured cursor baseline `(shape, blink)` from optional explicit `DECSCUSR 1..=6` override in `CursorState` / `CursorEngine`, and fix `CSI SP q` in `parser/handlers.rs` so omitted `Ps` maps to reset-to-default (`0`) rather than `1`. Expose initial cursor defaults through `TerminalOptions` / `TerminalBuilder` and live baseline updates through `apply_configuration` / `ConfigurationResize`, updating active plus saved/parked primary and alternate buffers while keeping explicit overrides intact.

In `harbor-ipc` (bumped to `PROTOCOL_VERSION = 24`), include `cursor: CursorSettings` on `ConfigUpdateDto`. `harbor-server` passes configured cursor defaults into newly spawned sessions and propagates baseline updates on live reload. `harbor` syncs `ConfigUpdateDto.cursor.unfocused` to `TerminalRenderPipeline` / `Cursor`, which draws a steady hollow outline rectangle when unfocused and configured as `hollow` (and stays hidden when configured as `hidden`), with no blink deadline scheduled for unfocused panes.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Config schema & reload | `harbor-config` → `harbor-server` | `[cursor]` table (`shape`, `blink`, `unfocused`; no unknown keys) | Validated `CursorSettings` with startup field fallback and strict atomic reload candidate validation |
| Session engine & reset | `harbor-server` → `harbor-terminal` (`TerminalOptions` / `TerminalBuilder` / `ConfigurationResize`) | Default `(shape, blink)` baseline on creation and reload | Baseline-plus-override state across active and saved/parked buffers; `DECSCUSR 0`/omitted & `RIS` restore baseline; `DECRQSS` reports effective `1..=6`; steady mode omits blink deadlines |
| IPC config sync | `harbor-server` → `harbor` client (`ConfigUpdateDto`, `harbor-ipc` v24) | Matching `PROTOCOL_VERSION = 24` | Initial and live-reloaded `CursorSettings` (including `unfocused`) without restart |
| Cursor rendering | `harbor-app` → `harbor-terminal::render::Cursor` | `TerminalSnapshot`, `focused`, `preedit_active`, `blink_visible`, `UnfocusedCursorStyle` | Focused shape with blink gating; unfocused `hidden` (no draw) or steady `hollow` outline (no blink wakeups) |

## End-to-End Tests

### Configured startup cursor style and blink scheduling
- **Given:** `config.toml` sets `[cursor]` with `shape = "bar"` and `blink = false`.
- **When:** A new terminal session starts without receiving any `DECSCUSR` sequence.
- **Then:** The session snapshot reports `CursorShape::Bar` and `cursor_blink == false`, `DECRQSS` (`DCS $ q SP q ST`) reports `6` (`6 SP q`), and `frame_demand` returns no blink deadline.

### `DECSCUSR 1..=6` override and `DECSCUSR 0` / omitted / `RIS` reset
- **Given:** A terminal configured with default `shape = "underline"` and `blink = false`.
- **When:** The application emits `CSI 5 SP q` (blinking bar), then emits: (a) `CSI 0 SP q`, (b) `CSI SP q` (omitted parameter), or (c) `RIS` (`ESC c`).
- **Then:** After `CSI 5 SP q`, effective style is blinking bar (`DECRQSS` reports `5`); after each of (a), (b), and (c), the explicit override clears and effective style returns to steady underline (`DECRQSS` reports `4`).

### Live config reload preserves active overrides and updates non-overridden buffers
- **Given:** Two active sessions (or a primary buffer and an alternate buffer): Session A has no `DECSCUSR` override; Session B received `CSI 2 SP q` (steady block).
- **When:** `config.toml` is hot-reloaded from `block` + `blink = true` to `bar` + `blink = false`.
- **Then:** Session A immediately switches to steady bar (and omits idle blink deadlines); Session B stays steady block until it later receives `CSI 0 SP q`, `CSI SP q`, or `RIS`, at which point it transitions to steady bar.

### Saved and parked buffers receive updated baseline
- **Given:** A session enters the alternate screen after leaving primary without a `DECSCUSR` override (and vice versa with a `DECSCUSR 1..=6` override on one buffer).
- **When:** `config.toml` is hot-reloaded with a new `[cursor]` baseline, and the session switches back to the other buffer.
- **Then:** Any buffer without an explicit override reflects the new baseline; any buffer with an active override retains that override until reset.

### Unfocused cursor rendering (`hidden` vs `hollow`) and no unfocused blink wakeups
- **Given:** A focused pane and an unfocused pane showing a blinking visible cursor (`DECTCEM` on, no active IME preedit).
- **When:** `unfocused = "hidden"` vs `unfocused = "hollow"` is active (including after live config reload).
- **Then:** With `"hidden"`, the unfocused pane draws no cursor quad. With `"hollow"`, the unfocused pane draws a steady hollow outline rectangle regardless of `blink_visible` phase (and suppresses it during preedit or when `DECTCEM` hides the cursor), without scheduling blink wakeups for the unfocused pane.

### Startup independent-field fallback vs atomic live-reload rejection
- **Given:** A `config.toml` containing `[cursor]` with an invalid `shape = "triangle"`, valid `blink = false`, and valid `unfocused = "hollow"`, or an unknown key.
- **When:** (a) Harbor starts up, vs (b) Harbor is already running with valid `[cursor]` settings and performs a manual/watched live reload.
- **Then:** At startup, invalid fields fall back independently to defaults while valid sibling fields apply and diagnostics are emitted. On live reload, the entire invalid candidate is rejected atomically and existing cursor baselines and unfocused mode remain unchanged.

## Decisions

- **Choice:** Place cursor configuration in an independent top-level `[cursor]` table (`shape`, `blink`, `unfocused`), keeping `[appearance]` strictly chrome-only.
  - **Reason/source:** Confirmed by user (2026-12-25); [ADR 0145](../adr/0145-configurable-terminal-cursor-style-and-decscusr-baseline.md), [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md).
- **Choice:** Default `shape = "block"`, `blink = true`, and `unfocused = "hidden"`.
  - **Reason/source:** Confirmed by user (2026-12-25); preserves backward compatibility with existing startup and unfocused-hidden behavior ([ADR 0145](../adr/0145-configurable-terminal-cursor-style-and-decscusr-baseline.md)).
- **Choice:** Use baseline-plus-override semantics for `DECSCUSR`, `RIS`, and live reload; treat both `CSI 0 SP q` and omitted-parameter `CSI SP q` as reset to user default.
  - **Reason/source:** Confirmed by user (2026-12-25); mirrors Harbor's existing OSC 10/11/12 baseline-plus-override reload contract ([ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0145](../adr/0145-configurable-terminal-cursor-style-and-decscusr-baseline.md)).
- **Choice:** Sync `CursorSettings` via `ConfigUpdateDto` by bumping `harbor-ipc` `PROTOCOL_VERSION` from `23` to `24`.
  - **Reason/source:** Confirmed by user (2026-12-25); aligns live reload and client-side unfocused rendering with [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md) and upcoming Settings UI [#355](https://github.com/wangjq4214/harbor/issues/355).
- **Choice:** *(explicit assumption)* `DECSTR` (`CSI ! p`) continues preserving cursor style.
  - **Reason/source:** Matches existing `CursorEngine::reset` behavior in [crates/harbor-terminal/src/screen/cursor.rs](../../crates/harbor-terminal/src/screen/cursor.rs).
- **Choice:** *(explicit assumption)* Unfocused hollow cursor uses a crisp 1–2 px outline stroke in the active cursor color (`palette.cursor`) framing the rendered cursor cell span (wide-cell aware for `Block` / `Underline`, single-cell for `Bar`).
  - **Reason/source:** Minimal visual extension matching existing `cursor_cell_span` geometry in [crates/harbor-terminal/src/render/cursor.rs](../../crates/harbor-terminal/src/render/cursor.rs) without introducing a separate unfocused color setting.
- **Choice:** *(explicit assumption)* Update bilingual configuration docs (`docs/app/configuration.md` and `docs/zh-CN/app/configuration.md`) and `config.example.toml` if present.
  - **Reason/source:** Matches repository bilingual doc policy ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)).

## Test Plan

- **Unit tests (`harbor-config`):** Valid/invalid `shape`, `blink`, `unfocused`, unknown-key rejection, startup independent-field fallback with diagnostics, and strict reload candidate rejection.
- **Emulation & scheduling tests (`harbor-terminal`):** Startup cursor defaults via `TerminalOptions` / `TerminalBuilder`, `DECSCUSR 1..=6` overrides, `DECSCUSR 0` and omitted `CSI SP q` reset to user default, `RIS` reset vs `DECSTR` preservation, `DECRQSS` reply values, live baseline reload across active and saved/parked primary/alt buffers, and `frame_demand` blink deadlines for steady/blinking/unfocused states.
- **IPC & server tests (`harbor-ipc`, `harbor-server`):** Codec round-trip and named-pipe round-trip for `ConfigUpdateDto.cursor` at `PROTOCOL_VERSION = 24`, new session spawn using configured `[cursor]`, and live reload broadcasting updated `ConfigUpdateDto` while preserving explicit `DECSCUSR` overrides.
- **Renderer / GPU tests (`harbor-terminal`):** Run with `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1` covering unfocused `hidden` (no draw) vs `hollow` (steady outline, wide-cell span, preedit/DECTCEM suppression).
- **Local quality gates:** `pwsh -NoProfile -File scripts/dev/check_quick.ps1`, `cargo clippy --all-targets --all-features -- -D warnings`, and `cargo test --workspace`.

## Out of Scope

- In-app Settings UI controls for cursor style (tracked separately in [#355](https://github.com/wangjq4214/harbor/issues/355)).
- Configurable cursor blink interval/rate (remains fixed at `BLINK_INTERVAL_MS`).
- Custom unfocused cursor color separate from `palette.cursor`.
- Per-profile (`[profiles.<id>]`) cursor style overrides.
