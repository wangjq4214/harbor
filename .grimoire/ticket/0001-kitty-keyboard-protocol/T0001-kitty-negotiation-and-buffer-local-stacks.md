# Kitty Negotiation and Buffer-Local Stacks

**Ticket ID:** T0001
**Source:** [Spec 0057](../../spec/0057-transport-gated-kitty-keyboard-protocol.md), GitHub Issue #161, [ADR 0117](../../adr/0117-transport-gated-kitty-keyboard-protocol.md), [ADR 0102](../../adr/0102-buffer-local-alternate-screen-ownership.md)
**Status:** Todo

## Goal

Implement Kitty keyboard protocol CSI negotiation (`CSI ? u`, `CSI > flags u`, `CSI < number u`, `CSI = flags ; mode u`) and buffer-local bounded primary/alternate mode stacks in `harbor-terminal`, strictly masking replies to implemented flags (`0` initially until encoder slices land).

## Affected Surfaces

- `crates/harbor-terminal/src/parser/handlers.rs` (CSI `>` / `<` / `=` / `?` `u` dispatch)
- `crates/harbor-terminal/src/screen.rs` and `crates/harbor-terminal/src/screen/cursor.rs` (buffer-local bounded stacks, `RIS` reset, `input_modes()`)
- `crates/harbor-terminal/src/model.rs` (`InputModes` Kitty flags field)
- `crates/harbor-ipc/src/codec.rs` (if `InputModes` serialization is updated alongside; coordinate with `T0002`)

## Approach

- Define an explicit `IMPLEMENTED_KITTY_KEYBOARD_FLAGS` bitmask constant (starting at `0` in `T0001`, updated by `T0003` and `T0004`) so `CSI ? u` replies and `InputModes` never advertise unimplemented flags.
- Store a bounded Kitty mode stack per screen buffer (`BufferState` / `TerminalModes`) so entering/exiting the alternate screen preserves and restores the primary stack per [ADR 0102](../../adr/0102-buffer-local-alternate-screen-ownership.md).
- Clear stacks on `RIS` (`ESC c`) and session teardown; enforce bounded stack capacity and Kitty pop/set (`1` replace, `2` OR, `3` AND-NOT) semantics safely on malformed/out-of-range params.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** `T0003`, `T0004`, `T0005`.
- **Coordination risks:** Shares `crates/harbor-terminal/src/model.rs` (`InputModes`) and `crates/harbor-ipc/src/codec.rs` with `T0002`; keep `InputModes` field naming and wire serialization coordinated.

## Acceptance

- [ ] `CSI > flags u` pushes onto the active buffer stack, `CSI < [n] u` pops `n` (default `1`, clamping to empty), and `CSI = flags ; mode u` updates the active top (pushing if empty) for modes `1`, `2`, `3`.
- [ ] `CSI ? u` responds with `CSI ? <active & IMPLEMENTED_KITTY_KEYBOARD_FLAGS> u` (verified `0` in `T0001`) and masks stored/reported bits strictly to `1..=31`.
- [ ] Entering the alternate screen starts with an empty alternate stack while leaving primary intact; exiting restores primary's stack.
- [ ] `RIS` (`ESC c`) resets the active stack; stack capacity is bounded against unbounded memory growth.
- [ ] Unit tests in `crates/harbor-terminal` pass under `pwsh -NoLogo -NoProfile -File scripts/dev/test_cargo.ps1 --locked -p harbor-terminal`.

## Out of Scope

- Encoding Kitty key sequences (`T0003`, `T0004`).
- Modifying `winit` / `harbor-widget` / `harbor-app` keyboard event types (`T0002`).
