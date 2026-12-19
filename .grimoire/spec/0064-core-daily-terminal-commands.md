# Core Daily-Use Terminal Commands: Runtime Font Zoom, Clear Scrollback, and Hard Reset

**Spec ID:** 0064
**Status:** Draft
**Date:** 2026-12-19
**Sources:** GitHub Issue #266 (https://github.com/wangjq4214/harbor/issues/266), Conversation refinement (2026-12-19), [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md).

## Requirements

- **R1 — Command catalog & default bindings (`harbor-app`):**
  - Register five palette-visible `AppCommand` entries in `build_command_registry` (`crates/harbor-app/src/command.rs`):
    - `terminal.zoom-in` — default shortcut `Ctrl+=`, always available.
    - `terminal.zoom-out` — default shortcut `Ctrl+-`, always available.
    - `terminal.zoom-reset` — default shortcut `Ctrl+0`, always available.
    - `terminal.clear-scrollback` — default unbound (`None`), primary-screen only (`AppCommand::requires_primary_screen() == true`).
    - `terminal.reset` — default unbound (`None`), always available (both primary and alternate screens).
  - All five commands participate in `[keybindings.*]` TOML override resolution (`resolve_keybindings` / `validate_keybindings`) per [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md) and Command Palette availability/focus rules per [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md): successful and no-change invocations emit no toast notice and return focus to the active terminal.
- **R2 — Runtime session-only font zoom (`harbor` client):**
  - Scope is client window-wide across all panes in `RemotePaneRegistry` (governing terminal grid and text metrics only; never mutating application chrome/widget UI fonts per [ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md)).
  - Step size is `±2.0`, clamped to `6.0..=144.0` (matching `harbor_config::FontSettings` validation bounds). `terminal.zoom-reset` restores the active `config.toml` `font.size` baseline.
  - Changing the runtime font size replaces pane fonts via `RemotePaneRegistry`, recomputes `TextMetrics`, invalidates cached pane sizes/geometry, and triggers ordinary bounded resize to `harbor-server` over IPC while preserving session and PTY identity.
  - Never mutates `config.toml`.
  - Any accepted configuration reload (`ConfigUpdateDto`, manual or watched) clears the runtime zoom override back to `config.toml`'s `font.size` (aligning with [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md) `AppearanceSessionOverride`). Closing and reattaching `harbor.exe` starts at `config.toml`'s `font.size`.
- **R3 — Clear scrollback (`terminal.clear-scrollback`):**
  - Available only on the primary screen (`AppCommand::requires_primary_screen() == true`): disabled in Command Palette while the alternate screen is active; if user-bound to a key, passes through to the child application in alternate screen.
  - Clears primary scrollback history while keeping live screen cells and cursor intact (same core semantics as `Screen::erase_display(3)`: clears scrollback, resets `review_anchor`, prunes OSC 133 `command_tracker` to remaining projection, and prunes evicted Kitty graphics placements) and emits an updated terminal projection.
  - No-op when scrollback is already empty (no error or toast notice).
- **R4 — Safe hard terminal reset (`terminal.reset`):**
  - Always available on both primary and alternate screens (enabling recovery from stuck TUI or alternate-screen modes).
  - Keeps the PTY child process alive (does not terminate/restart the shell or write bytes to the PTY).
  - Performs full `RIS` state reset on `Terminal` / `ServerSession`:
    - Calls `Screen::reset_display()` (exits alternate screen, clears screen and scrollback, clears synchronized output and focus reporting, and resets cursor, margins, pen, charsets, tab stops, hyperlinks, OSC 133 tracker, and Kitty graphics).
    - Resets `TerminalParser` back to ground state (including the DCS collector and Kitty graphics decoder) so interrupted escape or UTF-8 sequences cannot corrupt subsequent output.
    - Clears transient session/UI state: selection, IME `preedit`, active session search state/highlights, runtime OSC 10/11/12 and OSC 4 color overrides (restoring the configured palette), and dynamic window/tab title (restoring the shell fallback).
    - Preserves `launch_provenance`, `project_recognition`, and `working_directory` so Quick Save and split/profile directory inheritance remain intact.
- **R5 — Bilingual documentation:**
  - Update [docs/app/commands.md](../../docs/app/commands.md) and [docs/zh-CN/app/commands.md](../../docs/zh-CN/app/commands.md) with all five commands, their default shortcuts, alternate-screen behavior, and session-only zoom semantics per [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md).

## Solution

Extend the application command registry in `harbor-app` with five commands (`terminal.zoom-in`, `terminal.zoom-out`, `terminal.zoom-reset`, `terminal.clear-scrollback`, `terminal.reset`). Handle font zoom entirely in the `harbor` frontend client (`RemoteSessionCoordinator` / `RemotePaneRegistry`) as an in-memory `font.size` override layered over the configured `ConfigUpdateDto` baseline, reusing the existing font-replacement and bounded-resize pipeline while clearing the override on configuration reload. Handle `terminal.clear-scrollback` and `terminal.reset` over versioned IPC (`PROTOCOL_VERSION` bumped from `7` to `8`) so `harbor-server` executes buffer/parser/session state mutations authoritatively inside `Terminal` and `ServerSession` and publishes updated projections/topology to attached clients.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Command Registry & Palette | `crates/harbor-app/src/command.rs`, `workspace/palette.rs` | Unique stable command IDs, default chords, primary-screen predicate | Five palette-visible `AppCommand` descriptors, `[keybindings.*]` TOML override resolution, and source-aware palette availability/focus handling |
| Client Font Zoom & Metric Resize | `src/remote_session.rs`, `src/remote_session/commands.rs`, `src/remote_session/pane_registry.rs` | Configured `FontSettings` baseline, zoom command requests, `ConfigUpdateDto` reloads | Window-wide runtime `font.size` override (`±2.0`, clamped `6.0..=144.0`), `TextMetrics` recomputation, pane font replacement, bounded IPC resize, and reset on config reload |
| IPC Protocol | `crates/harbor-ipc/src/lib.rs`, `protocol.rs`, `codec.rs` | `PROTOCOL_VERSION = 8`, `SessionIdDto` | Typed `ClientMessage` variants for `ClearScrollback` and `ResetTerminal` with lossless codec round-trip |
| Terminal Engine & Server Session | `crates/harbor-terminal/src/lib.rs`, `parser.rs`, `screen.rs`; `crates/harbor-server/src/workspace/commands.rs`, `runtime.rs` | Active `SessionIdDto`, server-owned `Terminal` and `ServerSession` | Scrollback erasure preserving live screen; full `RIS` + parser + selection/preedit/search/OSC color/title reset keeping PTY, `launch_provenance`, `project_recognition`, and `working_directory` intact |
| Bilingual User Documentation | `docs/app/commands.md`, `docs/zh-CN/app/commands.md` | Delivered command IDs, default bindings, and semantics | Synchronized English and Simplified Chinese command tables and behavior notes |

## End-to-End Tests

### E1 — Runtime font zoom in/out/reset updates terminal metrics without mutating `config.toml`
- **Given:** Harbor runs with `config.toml` `font.size = 24.0` across one or more panes in the active window.
- **When:** The user invokes `terminal.zoom-in` (`Ctrl+=`), `terminal.zoom-out` (`Ctrl+-`), repeated zoom steps to bounds, and `terminal.zoom-reset` (`Ctrl+0`).
- **Then:** Terminal `font.size` steps by `±2.0`, clamps cleanly to `6.0..=144.0`, updates `TextMetrics` and triggers bounded IPC pane resize for all window panes, `Ctrl+0` restores `24.0`, chrome/UI font size is unchanged, and `config.toml` remains untouched on disk.

### E2 — Configuration reload clears runtime font zoom override and reattach starts at baseline
- **Given:** The user zoomed runtime font size to `30.0` while `config.toml` specifies `24.0`.
- **When:** A configuration reload (`ConfigUpdateDto`, manual or watched) is accepted; separately, `harbor.exe` detaches and reattaches to `harbor-server`.
- **Then:** Accepted configuration reload clears the runtime override back to `config.toml`'s `font.size`; reattaching `harbor.exe` also starts at `config.toml`'s `font.size`.

### E3 — `terminal.clear-scrollback` on primary screen clears history while preserving viewport
- **Given:** The active session is on the primary screen with scrollback lines above the live viewport and non-empty viewport content/cursor state.
- **When:** The user invokes `terminal.clear-scrollback` from the Command Palette (or a user-configured keybinding).
- **Then:** Primary scrollback is cleared, `review_anchor` and pruned OSC 133/Kitty placements are updated, live viewport cells and cursor remain intact, and the palette closes without a toast notice (including when scrollback was already empty).

### E4 — `terminal.clear-scrollback` on alternate screen is disabled in palette and passes through
- **Given:** The active session is running an alternate-screen application and `terminal.clear-scrollback` is bound by the user or viewed in the Command Palette.
- **When:** The user opens the Command Palette or presses the user-configured shortcut.
- **Then:** The palette row for `terminal.clear-scrollback` is disabled; pressing a user-configured shortcut passes the key through to the alternate-screen child without altering primary scrollback.

### E5 — `terminal.reset` recovers corrupted terminal state while preserving PTY and session context
- **Given:** A session is in alternate screen with active mouse/cursor/pen modes, a mid-escape `TerminalParser` state, an active selection, IME `preedit`, search highlights, runtime OSC 10/11/12 or OSC 4 color overrides, a dynamic title, plus recorded `launch_provenance`, `project_recognition`, and `working_directory`.
- **When:** The user invokes `terminal.reset`.
- **Then:** `Screen::reset_display()` and `TerminalParser` reset restore a clean primary screen and ground parser state; selection, `preedit`, search highlights, OSC color overrides, and dynamic title are cleared back to configured defaults/shell fallback; and the PTY child process stays alive with `launch_provenance`, `project_recognition`, and `working_directory` preserved.

### E6 — Keybinding overrides and Command Palette availability apply uniformly
- **Given:** User `[keybindings.*]` overrides in `config.toml` and active/alternate screen contexts.
- **When:** Valid and conflicting keybinding overrides are loaded and commands are invoked via shortcuts or Command Palette.
- **Then:** All five commands resolve atomically under `[keybindings.*]` override rules, render effective shortcuts (or `Unbound`) in the Command Palette, and return focus to the active terminal on completion.

## Decisions

- **Choice:** Name the zoom commands `terminal.zoom-in`, `terminal.zoom-out`, and `terminal.zoom-reset` with window-wide scope, `±2.0` step size clamped to `6.0..=144.0`, and clear the runtime override on configuration reload.
  - **Reason/source:** Aligns with terminal-only font isolation ([ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md)), existing `FontSettings` validation bounds (`crates/harbor-config/src/lib.rs`), shared `RemotePaneRegistry` metrics, and session-override precedence on config reload ([ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).
- **Choice:** Restrict `terminal.clear-scrollback` to the primary screen (`requires_primary_screen() == true`).
  - **Reason/source:** Matches existing primary-buffer scroll and shell workflow commands (`PageUp`, `PageDown`, `shell.*`) and avoids mutating hidden primary scrollback behind an active alternate-screen TUI ([ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md)).
- **Choice:** Keep `terminal.reset` always available and preserve the PTY child process, `launch_provenance`, `project_recognition`, and `working_directory`, while resetting `Screen` (`RIS`), `TerminalParser`, selection, `preedit`, search, OSC color overrides, and dynamic title.
  - **Reason/source:** Satisfies Issue #266's safe hard reset requirement for recovering corrupted modes/TUI sessions without killing the running shell or breaking Quick Save and split/profile directory inheritance.

## Test Plan

- **Command registry & keybindings (`crates/harbor-app`):** Verify uniqueness, default chords (`Ctrl+=`, `Ctrl+-`, `Ctrl+0`, unbound for `clear-scrollback` and `reset`), `requires_primary_screen()`, `[keybindings.*]` overrides, and palette availability/focus behavior.
- **Terminal engine (`crates/harbor-terminal`):** Unit/integration tests for `Terminal::clear_scrollback` (primary viewport preserved, scrollback/anchors/OSC 133/placements cleared) and `Terminal::reset` (`Screen::reset_display()`, `TerminalParser` mid-sequence recovery, selection/preedit/OSC colors cleared, `launch_provenance`/`project_recognition` retained).
- **IPC codec (`crates/harbor-ipc`):** `PROTOCOL_VERSION == 8` and round-trip tests for `ClearScrollback` and `ResetTerminal` messages.
- **Server workspace & client zoom (`crates/harbor-server`, `src/remote_session`):** Verify server command dispatch, search/title reset with preserved `working_directory`, client runtime zoom stepping/clamping/reset, config reload override clearing, and `HARBOR_TEST_GPU=dx12-warp` GPU font-reload/metric-resize smoke coverage.
- **Quality gates:** Run `pwsh -NoProfile -File scripts/dev/check_quick.ps1`, `cargo clippy --all-targets --all-features -- -D warnings`, and `cargo test --workspace`.

## Out of Scope

- Persistent mutation of `config.toml` from zoom shortcuts (explicit non-goal of Issue #266).
- Per-pane independent font sizes or scaling application chrome/widget UI fonts.
- Restarting or signaling the PTY child process during `terminal.reset`.
- Additional default zoom chords beyond `Ctrl+=`, `Ctrl+-`, `Ctrl+0` (such as `Ctrl++` or numpad chords; users can configure alternative bindings in `[keybindings.*]`).
