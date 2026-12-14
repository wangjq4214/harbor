# Transport-Gated Kitty Keyboard Protocol

**Spec ID:** 0057
**Status:** Draft
**Date:** 2026-12-14
**Sources:** GitHub Issue #161 (parent #151), Issue #171 transport verification (`docs/verification/0171-conpty-codepage-extension-probes.md`, local verification record), [ADR 0117](../adr/0117-transport-gated-kitty-keyboard-protocol.md), [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md), [ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), and conversation refinement decisions.

## Requirements

1. **Negotiation, mode stack, and strict flag advertisement**
   - Support the [Kitty keyboard protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) negotiation sequences: query (`CSI ? u`), push (`CSI > flags u`), pop (`CSI < number u`), and set (`CSI = flags ; mode u` with replace `1`, OR `2`, and AND-NOT `3` modes).
   - Target all 5 progressive enhancement flags (`1 | 2 | 4 | 8 | 16` = `31`: disambiguate escape codes, report event types, report alternate keys, report all keys as escape codes, report associated text).
   - Strictly mask `CSI ? flags u` replies and runtime encoding to implemented flags at every delivery increment; never advertise unimplemented bits.
   - Maintain independent bounded mode stacks for primary and alternate screen buffers; entering/leaving the alternate screen preserves and restores the primary stack without mutating it.
   - Reset mode stacks on `RIS` (`ESC c`) and session exit so ordinary input is restored without stuck modes.

2. **Platform-independent rich keyboard input boundary**
   - Preserve press/repeat/release event type, logical/unshifted/shifted/base-layout key identity, associated text, standalone modifier keys (`Shift`, `Ctrl`, `Alt`, `Super`/`Meta` with left/right distinction where available), keypad/location distinction, and lock-key states (`CapsLock`, `NumLock`) across `harbor-widget` (`winit` adapter → `KeyboardEvent`), `harbor-app` (`terminal_view`), `harbor-ipc` (`PROTOCOL_VERSION` 2), and `harbor-terminal` (`TerminalKeyboardEvent` / `TerminalKey`).
   - Preserve exact legacy xterm/VT byte encoding when effective Kitty keyboard flags equal `0`.

3. **Full 5-flag Kitty key encoding**
   - **Flag 1 (Disambiguate escape codes):** Emit disambiguated `CSI ... u` / Kitty functional key encodings for keys/modifier combinations that collide or lose modifiers in legacy encoding (e.g., `Escape`, `Enter`, `Tab`, `Backspace`, modified keys, keypad keys).
   - **Flag 2 (Report event types):** Emit `:1` (press), `:2` (repeat), and `:3` (release) sub-parameters when requested (eliding `:1` or following Kitty encoding rules per spec).
   - **Flag 4 (Report alternate keys):** Include `:shifted_key:base_layout_key` sub-parameters as specified when shifted or differing base-layout keys apply.
   - **Flag 8 (Report all keys as escape codes):** Encode all keys (including plain keys and standalone modifier keys) as Kitty escape sequences rather than raw bytes.
   - **Flag 16 (Report associated text):** Include `;text_codepoints` parameters for keys producing text when requested.

4. **Windows desktop lifecycle, precedence, and IME invariants**
   - **Layout & AltGr:** Handle non-US layouts and Windows AltGr combinations cleanly without injecting spurious `Ctrl+Alt` modifiers when AltGr produces a character.
   - **Precedence & modal isolation:** Matched [Application Keybindings](../CONTEXT.md#application-keybindings) ([ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md)) and the [Confirmation Input Gate](../CONTEXT.md#confirmation-input-gate) ([ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md)) retain precedence over terminal Kitty key encoding.
   - **IME duplicate suppression:** Active IME composition and commits must not emit duplicate Kitty `CSI u` sequences alongside committed IME text.
   - **Focus-loss & exit recovery:** Window focus loss clears local host held-key and IME suppression state without mutating application-owned protocol stacks; application or alternate-screen exit restores ordinary input without stuck modes.

5. **Transport-gated verification & documentation**
   - Accepted transport scope is strictly **Native Windows VT Input (`ENABLE_VIRTUAL_TERMINAL_INPUT`)** and **direct WSL**.
   - Acceptance requires both exact encoder tests and Windows runtime application-visible input traces; a successful ConPTY pipe write alone does not prove acceptance.
   - Update protocol and compatibility documentation (`docs/terminal/vt.md`, `docs/terminal/compatibility.md`, `docs/developer/roadmap.md`) only for implemented and evidenced behavior, preserving exclusions explicitly.

## Solution

Extend the terminal parser, buffer-local screen state, input encoder, and client-server input pipeline in staged increments behind a strict implemented-flag mask. Keep `Screen` mode stacks buffer-local per [ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md) and expose the effective top-of-stack flags in `InputModes`. Expand the keyboard vocabulary from `winit` through `harbor-widget`, `harbor-app`, `harbor-ipc` (version `2`), and `harbor-terminal` so `harbor-terminal::input` remains the single authoritative Kitty encoder for both direct headless sessions and `harbor-server` PTY sessions.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| CSI parser → Screen | `harbor-terminal/src/parser/handlers.rs` → `screen.rs` | Validated `CSI > / < / = / ? u` params | Buffer-local bounded stack push/pop/set/reset and `CSI ? (active & implemented) u` reply |
| Native host → Widget | `harbor-widget/src/winit.rs` → `input/event.rs` | `winit` `KeyboardInput`, `ModifiersState`, `Ime`, `Focused` | Rich `KeyboardEvent` (press/repeat/release, key/alt keys, text, location, locks), focus/IME quarantine |
| Client → Server IPC | `harbor-app/src/terminal_view.rs` → `harbor-ipc` (`PROTOCOL_VERSION` 2) → `harbor-server` | `TerminalEvent::Keyboard` & `InputModes` | Lossless framed keyboard metadata and current active Kitty flags |
| Terminal encoder → PTY | `harbor-terminal/src/input.rs` → `harbor-pty` (ConPTY) | `TerminalEvent` + `InputModes` (including Kitty flags) | Exact Kitty `CSI ... u` / functional sequences (when flags > 0) or legacy xterm bytes (when flags == 0) |

## End-to-End Tests

### Negotiation and alternate-screen stack isolation
- **Given:** A live session in the primary buffer with Kitty flags `0`.
- **When:** An application enters the alternate screen, pushes Kitty flags (`CSI > 1 u`), queries (`CSI ? u`), and exits the alternate screen (or triggers `RIS`).
- **Then:** The query replies with only implemented active bits (`CSI ? 1 u` once Flag 1 is implemented); exiting the alternate screen restores the primary stack (`0`) and ordinary legacy key encoding without stuck modes.

### Disambiguation and event types on Native VT Input and direct WSL
- **Given:** A Native Windows VT Input child (`ENABLE_VIRTUAL_TERMINAL_INPUT`) or direct WSL raw-tty probe after `CSI > 3 u`.
- **When:** `Ctrl+a`, `Shift+Enter`, and a key press/repeat/release sequence occur through the input path.
- **Then:** The application receives exact `CSI 97;5u`, `CSI 13;2u`, and `:1` / `:2` / `:3` event-type sequences via its terminal input (not merely a host pipe-write return), and `CSI < u` restores legacy encoding.

### Alternate keys, report-all-keys, and associated text
- **Given:** An application negotiating Flags `4`, `8`, and `16` (`CSI > 31 u` once all 5 flags are implemented).
- **When:** Shifted keys, non-US layout keys, standalone modifiers, and text-producing keys are pressed.
- **Then:** Encoded sequences carry the expected shifted/base-layout alternate key fields, modifier key events, and UTF-32 associated text codepoints per the Kitty specification.

### AltGr, shortcut precedence, IME, and focus-loss recovery
- **Given:** An active Kitty-enabled terminal session alongside Harbor application keybindings, an in-window confirmation overlay, or an active Windows IME composition.
- **When:** The user presses an application shortcut, interacts with a modal confirmation overlay, commits IME text, uses AltGr to type a character, or loses and regains window focus.
- **Then:** Application shortcuts and modal confirmation intercept before PTY encoding; AltGr characters do not emit spurious `Ctrl+Alt`; IME commits emit text once without duplicate `CSI u`; focus loss clears local held-key/IME suppression without corrupting the application's Kitty stack.

## Decisions

- **Choice:** Target all 5 Kitty progressive enhancement flags (`1 | 2 | 4 | 8 | 16`), strictly masking `CSI ? u` to implemented flags at every slice.
  - **Reason/source:** Confirmed in refinement; enforces Issue #161's rule against advertising unimplemented flags while delivering full protocol capability.
- **Choice:** Gate #161 acceptance strictly on **Native Windows VT Input** and **direct WSL**; keep Classic Console Input and `tmux` unsupported, and SSH `NOT RUN`.
  - **Reason/source:** Confirmed in refinement based on `docs/verification/0171-conpty-codepage-extension-probes.md` (`LIMITED-SUPPORT FEASIBILITY`) and [roadmap](../../docs/developer/roadmap.md).
- **Choice:** Bump `harbor-ipc` `PROTOCOL_VERSION` from `1` to `2` to carry rich keyboard metadata and Kitty `InputModes`.
  - **Reason/source:** [ADR 0117](../adr/0117-transport-gated-kitty-keyboard-protocol.md) and [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md) client-server architecture.
- **Choice (Assumptions):**
  - Primary and alternate screen stacks are bounded fixed/capped stacks per [ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md) (exact capacity chosen during implementation to bound per-session memory and match Kitty's stack-overflow policy).
  - Lock-key (`CapsLock`/`NumLock`) acquisition on Windows uses host/winit modifier state or Win32 query fallback without leaking platform types into `harbor-terminal`.

## Test Plan

- **Unit & contract tests:** Parser `CSI > / < / = / ? u` dispatch and stack bounds; `harbor-widget`/`harbor-app`/`harbor-ipc` roundtrip serialization (`PROTOCOL_VERSION` 2); exhaustive Kitty 5-flag encoder matrix and legacy `flags == 0` regression tests; AltGr/IME/focus-loss/ADR-0040/ADR-0111 interaction tests.
- **Windows runtime traces:** Live ConPTY application-visible input traces on **Native Windows VT Input** (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and **direct WSL** (extending or complementing `conpty_transport_probe`, `conpty_native_child`, and `verify_extension_transport.py`), recorded under `docs/verification/` with revision, ConPTY/OS/app versions, expected vs. observed bytes, and honest `PASS / FAIL / NOT RUN / BLOCKED` status.
- **Workspace quality gates:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`
  - `pwsh -NoLogo -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace`
  - `python scripts/docs/check_docs.py`
  - `python scripts/ci/check_layout.py`

## Out of Scope

- **Windows Classic Console Input (`!ENABLE_VIRTUAL_TERMINAL_INPUT`):** ConPTY turns CSI-u into literal `vk=0, scan=0` characters; unsupported.
- **`tmux` (clean `3.2a` / unconfigured):** Intercepts queries, drops replies, and collapses keys; `DCS tmux;` passthrough is not implemented.
- **SSH and SSH + `tmux`:** Remain `NOT RUN` / excluded from #161 support claims until an authorized SSH endpoint is provisioned.
- **Pipe-write-only acceptance or advertising unimplemented flags:** Explicitly prohibited by Issue #161.

## Future Evolution

- Revisit SSH transport verification when an authorized SSH test host is provisioned and passes bidirectional application-visible input traces.
- Re-evaluate `tmux` extended-keys / passthrough behavior separately if Harbor later implements `tmux` passthrough support.
