# End-to-End Verification and Bilingual Documentation

**Ticket ID:** T0005
**Source:** [Spec 0062](../../spec/0062-vertical-tab-groups.md) (`E1`–`E8`, `Test Plan`), [ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md)
**Status:** Done

## Goal

Verify all vertical Tab Group requirements end-to-end across `harbor-server`, `harbor-ipc`, `harbor.exe` reattach, GPU rendering (`dx12-warp`), and Portable Mode, and publish matching bilingual user documentation.

## Affected Surfaces

- `tests/client_server_e2e.rs`: automated E2E coverage for E1–E8 (directory inheritance precedence, Named Profile fallback, per-group persistence across server restart & portable isolation, persistence toggle off, empty-group retention & ungroup-on-delete, and client detach/reattach topology sync).
- `crates/harbor-app-ui` GPU / mounted tests: `HARBOR_TEST_GPU=dx12-warp` coverage for expanded/collapsed groups, context menu overlay, `Compact` rail mode, and hover-merge highlight across dark/light/high-contrast presets.
- User documentation (per [ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md)): `docs/app/commands.md`, `docs/app/configuration.md` (documenting `tab-groups.json` isolation and directory precedence alongside `[shell]`/`[profiles]`), `docs/app/README.md` (or dedicated tab-groups guide if warranted), and exact `docs/zh-CN/app/` mirrors.

## Approach

- Execute all scope-matched CI checks defined in repository instructions:
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`
  - `cargo test --workspace` and `cargo clippy --all-targets --all-features -- -D warnings`
  - `python scripts/docs/check_docs.py`
- Ensure documentation strictly reflects implemented behavior and keeps English and Simplified Chinese docs synchronized.

## Dependencies and Coordination

- **Blocked by:** T0002, T0003, T0004.
- **Blocks:** None.
- **Coordination risks:** Update [ADR 0123](../../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md) and [Spec 0062](../../spec/0062-vertical-tab-groups.md) statuses only once acceptance criteria pass.

## Acceptance

- [ ] All E1–E8 scenarios in [Spec 0062](../../spec/0062-vertical-tab-groups.md) have passing automated coverage (or explicitly documented manual desktop observations if any native visual detail requires desktop inspection).
- [ ] `dx12-warp` GPU tests pass for tab rail groups, context menu, and drag highlights.
- [ ] Bilingual English and `zh-CN` user documentation is updated and `python scripts/docs/check_docs.py` passes.
- [ ] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` and workspace `cargo test` / `clippy` pass cleanly.

## Out of Scope

- Native Git UI features (future work referencing `TabGroup.default_directory`).
