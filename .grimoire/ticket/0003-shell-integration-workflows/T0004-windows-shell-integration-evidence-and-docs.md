# Windows Shell-Integration Runtime Evidence and Documentation

**Ticket ID:** T0004
**Source:** [Spec 0059](../../spec/0059-shell-integration-workflows.md), GitHub Issue #160, [ADR 0119](../../adr/0119-shell-integration-command-anchors-and-workflows.md)
**Status:** Open

## Goal

Validate all delivered `#160` shell-integration workflows on Windows against both an OSC 7/133-emitting shell and an unsupported fallback shell (`cmd.exe`), capture durable runtime verification evidence, and update Harbor's protocol, user, and developer documentation strictly for evidenced behavior.

## Affected Surfaces

- `docs/verification/0160-shell-integration-workflows.md` (new verification report)
- `docs/terminal/vt.md`, `docs/app/commands.md`, `docs/app/panes.md`, `docs/developer/roadmap.md`, `docs/developer/progress.md`

## Approach

- Execute reproducible Windows ConPTY / desktop verification scenarios covering:
  1. OSC 7 `SplitPane` local directory inheritance vs. `NewTab` default directory, `[shell].directory` override precedence, and untrusted/remote URI rejection.
  2. OSC 133 `PreviousPrompt` / `NextPrompt` navigation and `CopyCommandOutput` highlight + clipboard copy across soft-wrapped output, width resize reflow, and alternate-screen TUI entry/exit.
  3. Exit-status badge visibility (`Running` / `0` / non-zero) on an OSC 133 shell vs. hidden badge and clean fallback in `cmd.exe`, plus GUI detach/reattach state preservation.
- Record revision, dirty-tree state, OS/ConPTY/shell versions, exact commands, expected vs. observed outcomes, and honest `PASS / FAIL / NOT RUN / BLOCKED` statuses in `docs/verification/0160-shell-integration-workflows.md`.
- Update documentation to describe implemented `#160` workflows, keybindings/commands, split-only OSC 7 policy, and retained exclusions (`NewTab` non-inheritance, zero-config shell script injection excluded, remote URI non-local policy).
- Run all workspace quality gates after final edits.

## Dependencies and Coordination

- **Blocked by:** `T0003`.
- **Blocks:** None.

## Acceptance

- [ ] `docs/verification/0160-shell-integration-workflows.md` records reproducible Windows runtime evidence for both OSC 7/133 and `cmd.exe` fallback scenarios with honest `PASS / FAIL / NOT RUN / BLOCKED` reporting.
- [ ] `docs/terminal/vt.md`, `docs/app/commands.md`, `docs/app/panes.md`, `docs/developer/roadmap.md`, and `docs/developer/progress.md` reflect only implemented and evidenced `#160` behavior.
- [ ] All workspace quality gates pass after final edits:
  - `cargo fmt --all -- --check`
  - `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`
  - `pwsh -NoLogo -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace`
  - `python scripts/docs/check_docs.py`
  - `python scripts/ci/check_layout.py`

## Out of Scope

- Zero-configuration shell integration script injection or cross-window session restoration (`#168`).
