# Transport-Gated Kitty Keyboard Protocol

**Source:** [Spec 0057](../../spec/0057-transport-gated-kitty-keyboard-protocol.md), GitHub Issue #161 (parent #151), [ADR 0117](../../adr/0117-transport-gated-kitty-keyboard-protocol.md), `docs/verification/0171-conpty-codepage-extension-probes.md`
**Ticket folder:** `.grimoire/ticket/0001-kitty-keyboard-protocol/`

## Overview

Deliver the full 5-flag (`1 | 2 | 4 | 8 | 16`) Kitty keyboard protocol on Windows strictly for the verified **Native Windows VT Input** (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and **direct WSL** transport paths, preserving legacy xterm encoding at `flags == 0`, strict implemented-bit advertisement in `CSI ? u`, buffer-local primary/alternate stacks ([ADR 0102](../../adr/0102-buffer-local-alternate-screen-ownership.md)), application command precedence ([ADR 0040](../../adr/0040-application-command-dispatch-and-keybinding-precedence.md)), modal confirmation isolation ([ADR 0111](../../adr/0111-in-window-liquid-glass-confirmation-overlay.md)), and client-server IPC (`PROTOCOL_VERSION` 2, [ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).

## Delivery Surfaces

- **Parser & screen state:** `crates/harbor-terminal/src/parser/handlers.rs`, `screen.rs`, `screen/cursor.rs`, `model.rs` (`InputModes`)
- **Platform-independent input & IPC contract:** `crates/harbor-widget/src/winit.rs`, `input/event.rs`; `crates/harbor-app/src/terminal_view.rs`; `crates/harbor-ipc/src/lib.rs`, `protocol.rs`, `codec.rs`; `crates/harbor-terminal/src/types.rs`
- **Kitty key encoder & tests:** `crates/harbor-terminal/src/input.rs`
- **Host lifecycle, probes & documentation:** `crates/harbor-widget/src/winit.rs`, `crates/harbor-terminal/examples/conpty_transport_probe.rs`, `crates/harbor-pty/examples/conpty_native_child.rs`, `scripts/terminal/verify_extension_transport.py`, `docs/verification/`, `docs/terminal/vt.md`, `docs/terminal/compatibility.md`, `docs/developer/roadmap.md`

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| `T0001` | `T0003` | Encoder and `CSI ? u` advertisement need parsed Kitty stacks and `InputModes` flags |
| `T0002` | `T0003` | Disambiguation and press/repeat/release encoding require event types, keypad/location, and key identity at the terminal boundary |
| `T0003` | `T0004` | Flags `4`, `8`, and `16` build directly on the Flag `1`/`2` CSI-u & functional encoder and mask bitmask |
| `T0004` | `T0005` | End-to-end transport traces and full-feature documentation require all 5 implemented flags and desktop/IME hardening |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| `T0001`, `T0002` | Shared `crates/harbor-terminal/src/model.rs` and `crates/harbor-ipc/src/codec.rs` (`InputModes`) | `T0001` owns Kitty stack fields in `InputModes` while `T0002` owns `PROTOCOL_VERSION` 2 and `TerminalKeyboardEvent` codec; keep `InputModes` wire layout aligned |
| `T0003`, `T0004` | Shared `crates/harbor-terminal/src/input.rs` | Executed sequentially (`T0003` → `T0004`) to avoid overlapping encoder edits |

## Recommended Order

1. Run `T0001` and `T0002` in parallel (or `T0001` then `T0002`).
2. `T0003` (Flags `1 | 2` + strict bitmask `1 | 2`).
3. `T0004` (Flags `4 | 8 | 16` + full bitmask `31`).
4. `T0005` (AltGr/precedence/IME/focus hardening, Native VT & direct WSL application-visible traces, documentation updates).

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| `T0001` | [T0001-kitty-negotiation-and-buffer-local-stacks.md](./T0001-kitty-negotiation-and-buffer-local-stacks.md) | Parse `CSI > / < / = / ? u`, manage buffer-local bounded stacks, expose active flags masked to implemented bits |
| `T0002` | [T0002-rich-keyboard-input-boundary-and-ipc-contract.md](./T0002-rich-keyboard-input-boundary-and-ipc-contract.md) | Propagate rich keyboard metadata across `harbor-widget`, `harbor-app`, `harbor-ipc` (`PROTOCOL_VERSION` 2), and `harbor-terminal` |
| `T0003` | [T0003-kitty-disambiguation-and-event-types-encoding.md](./T0003-kitty-disambiguation-and-event-types-encoding.md) | Encode Flag `1` (disambiguation) and Flag `2` (press/repeat/release) and advertise bits `1 | 2` |
| `T0004` | [T0004-kitty-alternate-keys-all-keys-and-associated-text.md](./T0004-kitty-alternate-keys-all-keys-and-associated-text.md) | Encode Flags `4`, `8`, and `16` (alternate keys, all keys, associated text) and advertise full `31` |
| `T0005` | [T0005-layout-altgr-ime-focus-cleanup-and-transport-evidence.md](./T0005-layout-altgr-ime-focus-cleanup-and-transport-evidence.md) | Harden AltGr/IME/precedence/focus lifecycle, collect Native VT & direct WSL runtime traces, and update docs |
