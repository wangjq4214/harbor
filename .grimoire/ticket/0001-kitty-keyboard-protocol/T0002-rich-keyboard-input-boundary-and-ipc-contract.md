# Rich Keyboard Input Boundary and IPC Contract

**Ticket ID:** T0002
**Source:** [Spec 0057](../../spec/0057-transport-gated-kitty-keyboard-protocol.md), GitHub Issue #161, [ADR 0117](../../adr/0117-transport-gated-kitty-keyboard-protocol.md), [ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md)
**Status:** Done

## Goal

Extend the keyboard event boundary across `harbor-widget`, `harbor-app`, `harbor-ipc` (`PROTOCOL_VERSION` 2), and `harbor-terminal` to preserve all metadata required by Kitty flags `1..=16` while keeping legacy (`flags == 0`) terminal output and [ADR 0040](../../adr/0040-application-command-dispatch-and-keybinding-precedence.md) / [ADR 0111](../../adr/0111-in-window-liquid-glass-confirmation-overlay.md) routing behavior unchanged.

## Affected Surfaces

- `crates/harbor-widget/src/input/event.rs` and `crates/harbor-widget/src/winit.rs`
- `crates/harbor-app/src/terminal_view.rs` and `crates/harbor-app/src/terminal_view/tests.rs`
- `crates/harbor-ipc/src/lib.rs` (`PROTOCOL_VERSION = 2`), `crates/harbor-ipc/src/codec.rs`, `crates/harbor-ipc/src/protocol.rs`
- `crates/harbor-terminal/src/types.rs` and `crates/harbor-terminal/src/input.rs` (preserve `flags == 0` legacy behavior)

## Approach

- Capture from `winit` (`WindowEvent::KeyboardInput` + `ModifiersState`): press vs. repeat vs. release (`metadata.repeat`, `ElementState`), logical key, physical/base-layout key (`physical_key`), unshifted/shifted key equivalents where applicable, associated text (`event.text` / logical char without control text), key location (`Standard`/`Left`/`Right`/`Numpad`), standalone modifier key identities (`Shift`, `Ctrl`, `Alt`, `Super`/`Meta`, `CapsLock`, `NumLock`, etc.), and lock states (`CapsLock`, `NumLock`).
- Propagate this platform-independent vocabulary through `harbor-widget::KeyboardEvent` → `harbor-app::terminal_view` → `harbor-ipc` (`PROTOCOL_VERSION` 2) → `harbor-terminal::TerminalKeyboardEvent`.
- Keep `KeyUp` and standalone modifiers ignored by legacy encoding (`flags == 0`) so existing behavior is 100% preserved.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** `T0003`, `T0004`, `T0005`.
- **Coordination risks:** Shares `crates/harbor-ipc/src/codec.rs` (`InputModes`) with `T0001`; coordinate `InputModes` fields or land cleanly against `T0001`.

## Acceptance

- [x] `harbor-ipc::PROTOCOL_VERSION` is bumped to `2`, and codec roundtrip tests cover all new `TerminalKeyboardEvent` / `TerminalKey` / `TerminalModifiers` / `InputModes` fields.
- [x] `winit` → `harbor-widget` → `harbor-app` → `harbor-terminal` mapping tests verify press/repeat/release, keypad location, standalone modifier keys, lock states, associated text, and base-layout/shifted keys.
- [x] Existing application keybinding dispatch ([ADR 0040](../../adr/0040-application-command-dispatch-and-keybinding-precedence.md)), modal confirmation gate ([ADR 0111](../../adr/0111-in-window-liquid-glass-confirmation-overlay.md)), and legacy `flags == 0` terminal input tests continue passing without regression.

## Out of Scope

- Kitty CSI-u / functional key byte encoding (`T0003`, `T0004`).
- Parser `CSI ... u` handling (`T0001`).
