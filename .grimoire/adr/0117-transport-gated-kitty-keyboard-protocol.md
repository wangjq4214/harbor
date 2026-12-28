# Transport-Gated Kitty Keyboard Protocol

**Status:** Active
**Date:** 2026-12-14
**Applies to:** `crates/harbor-terminal/src/input/kitty.rs`, `crates/harbor-terminal/src/screen/modes.rs`, `crates/harbor-ipc/src/protocol/`
**Enforced by:** `crates/harbor-terminal/tests/conpty_keyboard_modes.rs`, `scripts/terminal/verify_kitty_keyboard.py`
**Revisit when:** ConPTY/tmux/SSH probe evidence validates additional transports for Kitty keyboard semantics.

## Context

Issue [#161](https://github.com/wangjq4214/harbor/issues/161) (`[N10]`) tracks progressive support for the [Kitty keyboard protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) on Windows. Because Harbor executes terminal sessions over bundled Windows ConPTY (`1.24.260710001`), Issue `#171` ran bidirectional ConPTY transport probes (`docs/verification/0171-conpty-codepage-extension-probes.md`, local verification record) before committing to implementation:

- **Native Windows VT Input** (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and **direct WSL (`Ubuntu`)** passed bidirectional query/push/pop (`CSI ? u`, `CSI > 1 u`, `CSI < u`), reply (`CSI ? 1 u`), and encoded key delivery (`CSI 97;5u`, `CSI 13;2u`) byte-for-byte.
- **Native Windows Classic Console Input** (`!ENABLE_VIRTUAL_TERMINAL_INPUT`) converted injected CSI-u sequences into literal `vk=0, scan=0` character `KEY_EVENT` records rather than semantic key events, making Kitty keyboard semantics unsupported on that path.
- **Clean `tmux 3.2a`** (`TERM=screen`) intercepted outer queries, timed out waiting for replies, collapsed `CSI 97;5u` to `0x01`, and dropped `CSI 13;2u`.
- **SSH** and **SSH + `tmux`** remained `NOT RUN` due to no provisioned authorized SSH endpoint.

Previously, Harbor's keyboard boundary (`harbor-widget` `KeyboardEvent` / `Key`, `harbor-terminal` `TerminalKeyboardEvent` / `TerminalKey` / `TerminalModifiers`, mirrored over `harbor-ipc`) omitted key-repeat/release distinctions, unshifted/shifted/base-layout keys, associated text, standalone modifier keys, and lock states (`CapsLock`/`NumLock`), and `Screen` did not yet track Kitty keyboard mode stacks. Existing boundaries must be preserved: [ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md) (application command precedence), [ADR 0102](./0102-buffer-local-alternate-screen-ownership.md) (buffer-local alternate-screen ownership), [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md) (modal confirmation input gate), and [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md) (client-server IPC separation).

## Decision

1. **Transport-gated support claims:** Accept and verify Kitty keyboard support strictly for **Native Windows VT Input (`ENABLE_VIRTUAL_TERMINAL_INPUT`)** and **direct WSL**. Keep Classic Console Input and unconfigured `tmux` explicitly unsupported, and keep SSH paths explicitly deferred (`NOT RUN`) until an authorized SSH endpoint is provisioned and verified with application-visible input traces.
2. **Full 5-flag progressive ceiling with strict implemented-bit advertisement:** Target all 5 Kitty progressive enhancement flags (`1 | 2 | 4 | 8 | 16` = `31`: disambiguate escape codes, report event types, report alternate keys, report all keys as escape codes, report associated text). Throughout incremental delivery, `CSI ? u` replies and active encoding MUST strictly mask to implemented flags and never advertise unimplemented bits.
3. **Buffer-local bounded mode stacks:** Primary and alternate screen buffers each own an independent bounded Kitty keyboard mode stack per [ADR 0102](./0102-buffer-local-alternate-screen-ownership.md); leaving the alternate screen restores the primary stack untouched. `RIS` (`ESC c`) and session exit clear mode stacks, while window focus loss clears local host/IME suppression state without mutating application protocol stacks.
4. **Versioned client-server rich keyboard boundary:** Extend the platform-independent keyboard event contract across `harbor-widget`, `harbor-app`, `harbor-ipc` (bumping `PROTOCOL_VERSION` from `1` to `2`), and `harbor-terminal` to carry press/repeat/release, logical/unshifted/shifted/base-layout key identity, associated text, standalone modifier keys, location/keypad metadata, and lock states (`CapsLock`/`NumLock`), while keeping legacy xterm encoding unchanged when effective Kitty flags are `0` and preserving [ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md) and [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md) precedence.

## Consequences

- Enables modern TUI applications on Native VT Input and direct WSL to negotiate and receive full 5-flag Kitty keyboard events without stuck modes, IME duplicates, or AltGr corruption.
- Requires coordinated `harbor-ipc` `PROTOCOL_VERSION` `1 -> 2` evolution across `harbor-server` and `harbor` clients.
- Requires both exact encoder unit tests and Windows runtime application-visible input traces for acceptance; successful ConPTY pipe writes alone do not qualify.
- Keeps unsupported/untested transports (`!ENABLE_VIRTUAL_TERMINAL_INPUT`, `tmux`, and `SSH`) explicitly excluded in protocol and compatibility documentation until separately proven.
