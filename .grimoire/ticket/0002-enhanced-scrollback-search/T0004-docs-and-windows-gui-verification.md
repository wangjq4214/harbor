# Docs and Windows GUI Verification

**Ticket ID:** T0004
**Source:** [Spec 0069](../../spec/0069-enhanced-scrollback-search.md), GitHub Issue #251
**Status:** Done

## Goal

Update EN/ZH command documentation strictly for delivered enhanced scrollback search behavior, capture interactive Windows GUI verification evidence under `docs/verification/`, and run all Issue #251 quality gates cleanly.

## Affected Surfaces

- `docs/app/commands.md` — document `Aa` (case-insensitive), `.*` (bounded linear-time regex), 3-way scope cycling (`CurrentPane` / `CurrentTab` / `AllTabs`), cross-pane/tab navigation semantics, inline error/partial status, and new `AppCommand` IDs (unbound globally by default).
- `docs/zh-CN/app/commands.md` — mirror the exact delivered behavior and command IDs in Simplified Chinese.
- `docs/verification/` — add interactive Windows GUI verification record for Issue #251 (covering `Aa`, `.*`, invalid/oversized regex feedback, 3-way scope cycling, cross-pane/tab jumping including collapsed tab groups, and multi-pane highlights).

## Approach

- Inspect the actual delivered behavior from T0001–T0003 before editing docs; document only what is implemented and verified.
- Run Harbor interactively on Windows against multi-pane and multi-tab sessions (including a collapsed tab group) and record concrete observations/screenshots/steps under `docs/verification/`.
- Execute all required quality gates and resolve any regressions surfaced before closing Issue #251.

## Dependencies and Coordination

- **Blocked by:** T0003 (requires complete terminal, IPC/server, and UI/client delivery).
- **Blocks:** None.
- **Coordination risks:** Doc checks (`check_docs.py`, `check_quick.ps1`) enforce valid links and layout across EN and ZH docs; keep both files synchronized.

## Acceptance

- [x] `docs/app/commands.md` and `docs/zh-CN/app/commands.md` accurately describe delivered search toggles, scopes, commands, bounds, and error/partial status.
- [x] Verification record saved under `docs/verification/0251-enhanced-scrollback-search.md` covering delivered commits, automated/GPU verification evidence, and the interactive Windows desktop visual checklist (`Aa`, `.*`, invalid/oversized regex, 3-way scope cycling, cross-pane/tab navigation with collapsed tab-group auto-expansion, and multi-pane highlights).
- [x] All Issue #251 and repository quality gates pass:
  - `cargo fmt --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace` (run via `scripts/dev/test_cargo.ps1 --workspace` so ConPTY assets are staged)
  - `python scripts/docs/check_docs.py`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`

## Out of Scope

- New feature changes beyond bug fixes discovered during verification.
- Updating documentation for undelivered or speculative behavior.
