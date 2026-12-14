# Layout, AltGr, IME, Focus Cleanup, and Transport Evidence

**Ticket ID:** T0005
**Source:** [Spec 0057](../../spec/0057-transport-gated-kitty-keyboard-protocol.md), GitHub Issue #161, [ADR 0117](../../adr/0117-transport-gated-kitty-keyboard-protocol.md), `docs/verification/0171-conpty-codepage-extension-probes.md`
**Status:** Done

## Goal

Harden Windows layout/AltGr handling, application-shortcut precedence, confirmation gate isolation, IME duplicate suppression, focus-loss recovery, and application-exit cleanup; capture reproducible Windows runtime application-visible input traces on **Native Windows VT Input** and **direct WSL**; and update verification and protocol documentation strictly for evidenced behavior.

## Affected Surfaces

- `crates/harbor-widget/src/winit.rs` and `crates/harbor-app/src/terminal_view.rs` (AltGr, IME suppression, focus-loss recovery, shortcut/confirmation precedence)
- `crates/harbor-terminal/examples/conpty_transport_probe.rs`, `crates/harbor-pty/examples/conpty_native_child.rs`, `scripts/terminal/verify_extension_transport.py` (or dedicated runtime trace harness/tests)
- `docs/verification/` (durable local verification report per `#161` & `docs/validation.md`)
- `docs/terminal/vt.md`, `docs/terminal/compatibility.md`, `docs/developer/roadmap.md`

## Approach

- Audit and test Windows AltGr (`Ctrl+Alt` synthetic vs. AltGr character production), IME composition/commit duplicate suppression under Flag `8`/`16`, focus-loss quarantine (clearing local held-key and IME suppression without altering the application's Kitty stack), and alternate-screen/process exit cleanup.
- Run live ConPTY end-to-end traces verifying application-visible input bytes (not just host pipe writes) on **Native Windows VT Input (`ENABLE_VIRTUAL_TERMINAL_INPUT`)** and **direct WSL** across negotiation (`CSI ? u`, `CSI > ... u`, `CSI < u`, `CSI = ... u`), Flags `1 | 2 | 4 | 8 | 16`, and exit restoration.
- Record revision, dirty-tree scope, OS/ConPTY/app versions, expected vs. observed results, and `PASS / FAIL / NOT RUN / BLOCKED` status honestly (keeping Classic Console Input and `tmux` unsupported and SSH `NOT RUN`), then update `docs/terminal/vt.md`, `docs/terminal/compatibility.md`, and `docs/developer/roadmap.md` strictly for evidenced behavior.

## Dependencies and Coordination

- **Blocked by:** `T0004` (requires all 5 Kitty flags and strict advertisement implemented).
- **Blocks:** None.
- **Coordination risks:** Final verification and doc gate; ensure quality gates run after final edits.

## Acceptance

- [x] Automated tests cover AltGr character production without spurious `Ctrl+Alt`, [ADR 0040](../../adr/0040-application-command-dispatch-and-keybinding-precedence.md) shortcut precedence, [ADR 0111](../../adr/0111-in-window-liquid-glass-confirmation-overlay.md) modal confirmation gate isolation, IME duplicate suppression, focus-loss recovery, and alt-screen/application-exit restoration.
- [x] Reproducible Windows runtime input-trace evidence on **Native Windows VT Input** and **direct WSL** is recorded under `docs/verification/` (proving application-visible encoded sequences, not pipe-write-only).
- [x] `docs/terminal/vt.md`, `docs/terminal/compatibility.md`, and `docs/developer/roadmap.md` accurately document implemented flags and explicitly retain exclusions for Classic Console Input, `tmux`, and `NOT RUN` SSH paths.
- [x] All workspace quality gates pass (`cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`, `pwsh -NoLogo -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace`, `python scripts/docs/check_docs.py`, `python scripts/ci/check_layout.py`).

## Out of Scope

- Implementing `tmux` `DCS tmux;` passthrough or claiming support on Classic Console Input (`!ENABLE_VIRTUAL_TERMINAL_INPUT`).
- Claiming SSH compatibility without an authorized SSH endpoint trace.
