# Bilingual CLI Documentation and Full Quality Gates

**Ticket ID:** T0004
**Source:** [Issue #263](https://github.com/wangjq4214/harbor/issues/263), [Spec 0082](../../spec/0082-cli-control-plane.md), [ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0139](../../adr/0139-cli-control-plane-over-harbor-ipc.md)
**Status:** Todo

## Goal

Document the implemented `harbor.exe ctl` CLI behavior in both English (`docs/app/`) and Simplified Chinese (`docs/zh-CN/app/`) following ADR 0120, and verify all applicable repository quality gates pass cleanly.

## Affected Surfaces

- `docs/app/` (e.g., new `cli.md` linked from `docs/app/README.md`, plus cross-references from `docs/app/commands.md` / `docs/app/troubleshooting.md` as appropriate) — document `ls`, `new`, `split`, `send`, `capture`, `focus`, flags, `HARBOR_PANE_ID`, `--json`, exit codes (`0`/`1`/`2`), Named Pipe isolation (`--instance`, `--pipe`, `harbor.portable`), v1 exclusions (`Floating Scratchpad Terminal`, `--ansi`), and the Windows GUI-subsystem interactive caveat (redirect/pipe for synchronous output).
- `docs/zh-CN/app/` — matching Simplified Chinese translation mirroring the English structure and links ([ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md)).

## Approach

- Keep English and Chinese docs strictly aligned with the exact flags, JSON fields, key names, and exit codes verified in `T0003`.
- Ensure the `commands.md` note distinguishing application command IDs from CLI subcommands links cleanly to the new CLI reference.
- Verify Issue #263's quality gates using the repository's actual doc-check script path: `python scripts/docs/check_docs.py` (invoked by `pwsh -NoProfile -File scripts/dev/check_quick.ps1`), noting in the verification summary that Issue #263 referenced `scripts/check_docs.py`.

## Dependencies and Coordination

- **Blocked by:** `T0003` (documentation must describe the finalized, tested CLI surface).
- **Blocks:** None.
- **Coordination risks:** Doc link and parity checks in `scripts/docs/check_docs.py` require matching relative links and language switchers across `docs/app/` and `docs/zh-CN/app/`.

## Acceptance

- [ ] Both `docs/app/` and `docs/zh-CN/app/` document all six `harbor.exe ctl` subcommands, flags, `HARBOR_PANE_ID`, `--json`, exit codes, instance isolation, v1 exclusions, and Windows GUI-subsystem redirection behavior.
- [ ] `cargo fmt --all -- --check` exits `0`.
- [ ] `cargo clippy --all-targets --all-features -- -D warnings` exits `0`.
- [ ] `cargo test --workspace` exits `0`.
- [ ] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (including `python scripts/docs/check_docs.py`, `python scripts/ci/check_layout.py`, and version/fixture checks) exits `0`.

## Out of Scope

- Source code changes beyond fixing any issue surfaced by the quality gates in scope of `T0001`–`T0003`.
- Unrelated documentation rewrites outside `harbor ctl`.
