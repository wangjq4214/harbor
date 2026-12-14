# Windows/WSL Runtime Evidence, Yazi Validation, and Docs

**Ticket ID:** T0005
**Source:** [Spec 0058](../../spec/0058-transport-gated-static-kitty-graphics.md), GitHub Issues #163 and #177, [ADR 0118](../../adr/0118-transport-gated-static-kitty-graphics.md), `docs/verification/0171-conpty-codepage-extension-probes.md`
**Status:** Todo

## Goal

Collect Windows runtime evidence for multi-chunk (`> 4096 B`) Kitty graphics over Native Windows VT Input and direct WSL, validate an interactive image-preview workload (such as `yazi`), record durable verification artifacts, and update protocol/compatibility/roadmap documentation strictly for evidenced scope.

## Affected Surfaces

- `crates/harbor-terminal/examples/conpty_transport_probe.rs`, `crates/harbor-pty/examples/conpty_native_child.rs`, `scripts/terminal/verify_extension_transport.py` (multi-chunk `> 4096 B` static image transmit/display/delete probe coverage)
- `docs/verification/` (new durable verification record with revision, OS/ConPTY/app versions, expected vs. observed results, artifacts, and `PASS / FAIL / NOT RUN / BLOCKED` table)
- `docs/terminal/vt.md`, `docs/terminal/compatibility.md`, `docs/developer/roadmap.md` (document implemented direct-transfer static Kitty graphics scope while explicitly excluding Classic Console Input, `tmux`, SSH `NOT RUN`, `t=f/t/s`, animation, and Unicode placeholders)

## Approach

- Exercise real `> 4096 B` multi-chunk `f=100` / `f=24` / `o=z` query, transmit, display, scroll/clip, and delete sequences through Harbor's production ConPTY path on both Native Windows VT Input (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and direct WSL.
- Run an interactive preview workload (such as `yazi` in direct WSL) verifying pane-scoped image preview display, scrolling/clipping, cleanup on navigation/exit/resize/`RIS`, and zero protocol text leakage.
- Run all workspace quality gates (`cargo fmt`, strict `clippy`, workspace tests, `check_docs.py`, `check_layout.py`) after final edits and update support docs only for verified behavior.

## Dependencies and Coordination

- **Blocked by:** `T0003` (IPC v3 client-server sync), `T0004` (`wgpu` `ImageLayer` presentation).
- **Blocks:** None (closes #163 delivery scope once verified).
- **Coordination risks:** Do not advertise Kitty graphics support in docs before runtime evidence passes (`#163` / `#177` rule).

## Acceptance

- [ ] Multi-chunk (`> 4096 B`) ConPTY runtime traces pass on Native Windows VT Input and direct WSL with honest `PASS / FAIL / NOT RUN / BLOCKED` recording.
- [ ] Real preview workload (`yazi` or documented equivalent) transmits, displays, scrolls/clips, and deletes static images in the intended pane and reclaims resources on resize/reset/close without leaking bytes.
- [ ] Durable verification record under `docs/verification/` includes revision, dirty-tree scope, OS/ConPTY/application versions, and known exclusions.
- [ ] `docs/terminal/vt.md`, `docs/terminal/compatibility.md`, and `docs/developer/roadmap.md` accurately reflect implemented scope and explicit exclusions; all workspace quality gates pass (`cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`, `scripts/dev/test_cargo.ps1 --locked --workspace`, `python scripts/docs/check_docs.py`, `python scripts/ci/check_layout.py`).

## Out of Scope

- Advertising or implementing Classic Console Input, `tmux`, SSH (`NOT RUN`), `t=f/t/s`, animation, Unicode placeholders, or Sixel.
