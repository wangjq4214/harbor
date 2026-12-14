# Kitty Alternate Keys, All Keys, and Associated Text (Flags 4, 8, 16)

**Ticket ID:** T0004
**Source:** [Spec 0057](../../spec/0057-transport-gated-kitty-keyboard-protocol.md), GitHub Issue #161, [ADR 0117](../../adr/0117-transport-gated-kitty-keyboard-protocol.md)
**Status:** Todo

## Goal

Extend `crates/harbor-terminal/src/input.rs` to implement Flag `4` (Report alternate keys), Flag `8` (Report all keys as escape codes), and Flag `16` (Report associated text), enabling full advertisement of all 5 flags (`1 | 2 | 4 | 8 | 16` = `31`).

## Affected Surfaces

- `crates/harbor-terminal/src/input.rs`
- `crates/harbor-terminal/src/screen.rs` / `crates/harbor-terminal/src/model.rs` (update `IMPLEMENTED_KITTY_KEYBOARD_FLAGS` to `1 | 2 | 4 | 8 | 16`)

## Approach

- **Flag 4:** Emit `:shifted_key` and `:base_layout_key` sub-parameters on the key-code field when shifted or base-layout keys differ per Kitty spec rules (omitting redundant empty sub-fields cleanly).
- **Flag 8:** Encode plain unmodified text keys, `Enter`/`Tab`/`Backspace`, and standalone modifier keys (`Shift_L`/`Shift_R`/`Ctrl_L`/`Ctrl_R`/`Alt_L`/`Alt_R`/`Super_L`/`Super_R`/`Caps_Lock`/`Num_Lock`, etc.) using Kitty CSI-u / functional sequences.
- **Flag 16:** Emit `;codepoint[:codepoint...]` associated-text parameters for key presses/repeats that produce text (and omit for releases or non-text keys per Kitty spec).
- Update `IMPLEMENTED_KITTY_KEYBOARD_FLAGS` to `31`.

## Dependencies and Coordination

- **Blocked by:** `T0003` (builds directly on the Flag `1 | 2` CSI-u and functional key encoder).
- **Blocks:** `T0005`.
- **Coordination risks:** Shares `crates/harbor-terminal/src/input.rs` with `T0003`; starts after `T0003` merges.

## Acceptance

- [ ] `CSI ? u` advertises all 5 implemented bits (`31` when all 5 are pushed, masking out any higher undefined bits).
- [ ] Encoder unit tests cover Flag `4` (shifted + base-layout sub-parameters), Flag `8` (plain keys + standalone left/right modifier keys), Flag `16` (single/multi-codepoint associated text and suppression on release), and combinations with Flags `1` and `2`.
- [ ] `pwsh -NoLogo -NoProfile -File scripts/dev/test_cargo.ps1 --locked -p harbor-terminal` passes with zero regressions.

## Out of Scope

- Live ConPTY runtime traces, AltGr/IME desktop verification, and documentation updates (`T0005`).
