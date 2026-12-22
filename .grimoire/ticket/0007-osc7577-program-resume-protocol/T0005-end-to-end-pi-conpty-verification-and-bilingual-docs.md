# End-to-End `pi` ConPTY Verification and Bilingual Documentation

**Ticket ID:** T0005
**Source:** [Spec 0076](../../spec/0076-osc7577-program-resume-protocol.md), [ADR 0133](../../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md), [ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md), GitHub Issue [#292](https://github.com/wangjq4214/harbor/issues/292)
**Status:** Done

## Goal

Validate the complete OSC 7577 v0.6 workflow end-to-end across restarts, `allowlist` / `deny` / elevation / isolation policies, and live Windows ConPTY `pi` execution; update bilingual user/security documentation; and pass all workspace quality gates.

## Affected Surfaces

- `tests/client_server_e2e.rs` (restart confirmation flow, `allowlist` auto-resume, `deny` token omission, `resume-records.json` instance isolation, IPC v15 token non-leakage, Quick Save prefill)
- `docs/terminal/vt.md` & `docs/zh-CN/terminal/vt.md` (document OSC 7577 syntax, plain `SHA-256` rule, Ignore-vs-Reject semantics, reset immunity, limits)
- `docs/terminal/security.md` & `docs/zh-CN/terminal/security.md` (document threat model, `OSC7577_TOKEN` redaction, elevation gate, `suspected_credentials`, DACL/SID protection, `.cmd`/`.bat` refusal, Unicode display escaping, non-trust of `OSC 7`/`9;9`)
- `docs/app/configuration.md` & `docs/zh-CN/app/configuration.md` (document `[resume]` table: `policy`, `trusted_programs`, `allow_elevated`, startup vs live reload, `resume-records.json` isolation)
- `docs/app/commands.md` & `docs/zh-CN/app/commands.md` (document `app.resume-sessions` and confirmation overlay behavior)

## Approach

- Reuse existing isolated E2E test server helpers in `tests/client_server_e2e.rs` (named/portable instances with `HARBOR_SERVER_NO_TRAY=1` and guaranteed cleanup) so tests never collide with a running Installed Harbor.
- Perform live manual verification under Windows ConPTY with `pi` emitting OSC 7577: verify token presence, report acceptance, clean restart, escaped preview in confirmation overlay, resumed `pi` continuity staying in interactive `pwsh` on exit, and `clear=1` removal.
- Update English and `zh-CN` docs together per `ADR 0120`, documenting only implemented and verified behavior.
- Explicitly note in `docs/terminal/vt.md` and `security.md` that `mac` is plain `SHA-256(body_before_mac + ":" + token)` (not RFC 2104 HMAC) and that `RIS`/`DECSTR` never clears resume records.

## Dependencies and Coordination

- **Blocked by:** `T0004` (requires completed IPC v15, confirmation UI, and Quick Save integration).
- **Blocks:** None.
- **Coordination risks:** Update bilingual docs in one pass after `T0002`/`T0004` stabilize exact `[resume]` field names and `app.resume-sessions` UX.

## Acceptance

- [ ] `tests/client_server_e2e.rs` passes new E2E tests covering restart confirmation, `allowlist` auto-resume, `policy = "deny"` token omission, dev/portable `resume-records.json` isolation, IPC v15 token non-disclosure, and `Quick Save` prefill.
- [ ] Live Windows ConPTY verification with `pi` emitting OSC 7577 succeeds and records observed evidence (resumed session continuity, clean `clear=1` discard, interactive `pwsh` retention on exit).
- [ ] All four documentation pairs (`docs/terminal/{vt,security}.md`, `docs/app/{configuration,commands}.md`, and `docs/zh-CN/` mirrors) are updated accurately with zero broken links.
- [ ] `pwsh -NoProfile -File scripts/dev/check_quick.ps1`, `cargo clippy --all-targets --all-features -- -D warnings`, and relevant `cargo test` workspace suites pass cleanly.

## Out of Scope

- Implementing `#250` workspace layout persistence.
- Adding WSL/SSH resume support or modifying unrelated documentation pages.
