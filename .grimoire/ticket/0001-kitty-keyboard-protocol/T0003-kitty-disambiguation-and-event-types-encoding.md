# Kitty Disambiguation and Event-Types Encoding (Flags 1 & 2)

**Ticket ID:** T0003
**Source:** [Spec 0057](../../spec/0057-transport-gated-kitty-keyboard-protocol.md), GitHub Issue #161, [ADR 0117](../../adr/0117-transport-gated-kitty-keyboard-protocol.md)
**Status:** Done

## Goal

Implement Kitty keyboard encoding for Flag `1` (Disambiguate escape codes) and Flag `2` (Report event types: press/repeat/release) in `crates/harbor-terminal/src/input.rs`, and enable advertisement of implemented bits `1 | 2` (`3`) in `CSI ? u`.

## Affected Surfaces

- `crates/harbor-terminal/src/input.rs`
- `crates/harbor-terminal/src/screen.rs` / `crates/harbor-terminal/src/model.rs` (update `IMPLEMENTED_KITTY_KEYBOARD_FLAGS` to `1 | 2`)

## Approach

- Implement Kitty functional key table and `CSI unicode-key-code ; modifiers[:event-type] u` / `CSI 1 ; modifiers[:event-type] final` / tilde-key encoding rules for Flag `1` and Flag `2` per the Kitty keyboard specification (including keypad functional key codes, `Escape`/`Enter`/`Tab`/`Backspace` disambiguation, modifier bitmask `1 + bits`, and lock-state bits `64`/`128` where applicable).
- Suppress `KeyUp` and `repeat` distinctions when Flag `2` is unset; emit `:2` for repeat and `:3` for release when Flag `2` is set (and omit `:1` for plain press per spec).
- Preserve legacy xterm encoding untouched when effective Kitty flags are `0`.

## Dependencies and Coordination

- **Blocked by:** `T0001` (needs negotiated Kitty flags in `InputModes`), `T0002` (needs press/repeat/release, key identity, and keypad/modifier metadata in `TerminalKeyboardEvent`).
- **Blocks:** `T0004`, `T0005`.
- **Coordination risks:** Modifies `crates/harbor-terminal/src/input.rs`; keep `T0004` queued strictly after `T0003`.

## Acceptance

- [x] `CSI ? u` advertises up to `1 | 2` (`3`), masking out unimplemented bits `4 | 8 | 16` even if pushed by an application.
- [x] Exhaustive encoder unit tests verify Flag `1` disambiguation (`Ctrl+a`, `Shift+Enter`, `Escape`, `Tab`, `Backspace`, modified arrows/F-keys/keypad) and Flag `2` press/repeat/release (`:2`, `:3`) transitions.
- [x] With flags `== 0`, all existing legacy xterm input tests pass byte-for-byte.

## Out of Scope

- Flags `4`, `8`, and `16` (`T0004`).
- Windows live ConPTY traces and AltGr/IME lifecycle verification (`T0005`).
