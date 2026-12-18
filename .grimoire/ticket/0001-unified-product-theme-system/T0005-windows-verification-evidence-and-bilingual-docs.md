# Windows Verification Evidence, Quality Gates, and Bilingual Documentation

**Ticket ID:** T0005
**Source:** [Spec 0061](../../spec/0061-unified-product-theme-and-live-appearance-switching.md) (R7; E1–E8), Issue #247 Verification and Definition of Done, [ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md)
**Status:** Todo

## Goal

Execute all quality gates, capture reproducible Windows runtime and visual verification evidence under `docs/verification/`, and update bilingual English and `zh-CN` user documentation strictly for the implemented and evidenced appearance behavior.

## Affected Surfaces

- `docs/verification/` (new verification report and captured runtime/visual evidence artifacts covering active/inactive windows, DPI changes, high-contrast/opaque fallbacks, chrome readability, and terminal text sharpness)
- `docs/app/configuration.md` & `docs/zh-CN/app/configuration.md` (document `[appearance]` TOML keys, presets, accessibility fallbacks, and live reload behavior)
- `docs/app/commands.md` & `docs/zh-CN/app/commands.md` (document Command Palette appearance-switching commands and session-override semantics)
- `docs/developer/design-system.md` & `.grimoire/adr/0121-application-appearance-presets-and-accessibility-fallbacks.md` (status/evidence links if appropriate once verified)

## Approach

- Run and record focused unit, mounted UI, and `HARBOR_TEST_GPU=dx12-warp` tests covering E1–E8.
- Run reproducible Windows native visual checks over quiet and busy terminal content, recording exact revisions, DPI scales, active/inactive window states, `dark`/`light`/`high-contrast`/opaque modes, and confirmation overlay readability/sharpness under `docs/verification/`.
- Update English user docs (`docs/app/configuration.md`, `docs/app/commands.md`) and 1:1 Simplified Chinese mirrors (`docs/zh-CN/app/configuration.md`, `docs/zh-CN/app/commands.md`) strictly matching implemented behavior and evidenced defaults ([ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md)).
- Run final repository quality gates after the last edit: `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, and `python scripts/docs/check_docs.py`.

## Dependencies and Coordination

- **Blocked by:** T0003 (Command Palette switching), T0004 (Windows host accessibility, backdrop fallback, active/inactive & DPI handling).
- **Blocks:** None.
- **Coordination risks:** Do not document unimplemented options or mark native visual acceptance complete without actual Windows runtime captures.

## Acceptance

- [ ] Reproducible Windows runtime/visual evidence is recorded under `docs/verification/` covering active/inactive windows, DPI changes, high-contrast/opaque fallbacks, chrome readability, and terminal text sharpness.
- [ ] All quality gates pass after the final edit: `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, and `python scripts/docs/check_docs.py`.
- [ ] Bilingual user documentation (`docs/app/configuration.md`, `docs/app/commands.md`, and `docs/zh-CN/app/` counterparts) accurately reflects implemented and evidenced behavior and passes `check_docs.py` parity checks.

## Out of Scope

- Documenting unimplemented features, N14 full-scene refraction, or terminal color-scheme catalogs.
