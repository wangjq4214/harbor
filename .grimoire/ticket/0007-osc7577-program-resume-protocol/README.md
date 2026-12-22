# OSC 7577 Program Resume Protocol

**Source:** [Spec 0076](../../spec/0076-osc7577-program-resume-protocol.md), [ADR 0133](../../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md), GitHub Issue [#292](https://github.com/wangjq4214/harbor/issues/292)
**Ticket folder:** `.grimoire/ticket/0007-osc7577-program-resume-protocol/`

## Overview

Deliver end-to-end, standalone support for the **Program Resume Protocol (OSC 7577 v0.6)** on local Windows sessions — authenticated with per-PTY `OSC7577_TOKEN` and plain `SHA-256(body_before_mac + ":" + token)` verification, guarded by explicit `[resume]` trust policy (`confirm` default, `allowlist`, `deny`, `allow_elevated = false`, `suspected_credentials`), persisted crash-safely in current-user-DACL `resume-records.json` (ready for `#250` reuse), executed verbatim inside interactive `pwsh` 7.3+ (refusing `.cmd`/`.bat` shims), and reviewed via `In-Window Confirmation Overlay` over `harbor-ipc` v15 with optional `Quick Save` prefill.

## Delivery Surfaces

- **PTY & terminal core (`harbor-pty`, `harbor-terminal`):** Per-PTY CSPRNG `OSC7577_TOKEN` injection/redaction, Windows Job Object / start-time / OS CWD helpers, strict OSC 7577 v0.6 parser, plain SHA-256 verifier, `±60s` + per-`pid` monotonic check, Ignore-vs-Reject events, and VT reset immunity.
- **Configuration & policy (`harbor-config`):** `[resume]` settings (`policy`, `trusted_programs`, `allow_elevated`), startup recovery vs atomic live reload, allowlist evaluation + `suspected_credentials` blocking, misleading-Unicode display escaper, and isolated `resume-records.json` path helpers.
- **Server lifecycle, persistence & executor (`harbor-server`):** PID-validated record tracker (~2s exit grace window, ancestor preference, clean-close discard vs quit/crash retention, non-retry on failure), atomic user-DACL + SID-bound `resume-records.json` persistence, policy-gated token injection, interactive `pwsh` 7.3+ verbatim-`argv` executor, and `allowlist` auto-resume.
- **IPC v15, UI & Quick Save (`harbor-ipc`, `harbor-app`, `harbor-app-ui`, `src/`):** `PROTOCOL_VERSION` `14 -> 15` DTOs/actions (token-free), `app.resume-sessions` Command Palette entry, startup/on-demand `In-Window Confirmation Overlay` in `PopupSlot` (`Confirmation Input Gate`), and optional `Quick Save` draft prefill (`ADR 0110`).
- **Verification & bilingual docs (`tests/`, `docs/`):** E2E coverage in `tests/client_server_e2e.rs`, live Windows ConPTY `pi` verification, `docs/terminal/{vt,security}.md`, `docs/app/{configuration,commands}.md`, `docs/zh-CN/` mirrors (`ADR 0120`), and workspace quality gates.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0003 | Server record tracker requires verified OSC 7577 terminal events, per-PTY token injection, and Windows Job-Object/start-time/CWD helpers |
| T0002 | T0003 | Server policy gating, persistence paths, and allowlist auto-resume require `[resume]` config parsing, trust evaluation, and isolated state path helpers |
| T0003 | T0004 | IPC v15 confirmation actions and Quick Save prefill require the server-side record store, lifecycle state, and resume executor |
| T0004 | T0005 | E2E restart/confirmation flows, live `pi` verification, and final documentation reflect the delivered IPC v15 and UI contract |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001, T0002 | Independent crates (`harbor-pty`/`harbor-terminal` vs `harbor-config`) — no shared code files | Execute in parallel; keep `OSC7577_TOKEN` and `suspected_credentials` contracts aligned with [Spec 0076](../../spec/0076-osc7577-program-resume-protocol.md) |
| T0003, T0004 | Shared `crates/harbor-server/src/workspace*` and `runtime.rs` touch points | Sequence `T0004` strictly after `T0003`; keep server record store interface clean for future `#250` reuse |
| T0004, T0005 | UI/command naming (`app.resume-sessions`) and TOML key docs | Freeze exact `[resume]` field names and `app.resume-sessions` behavior in `T0002`/`T0004` before updating bilingual docs in `T0005` |

## Recommended Order

1. `T0001` and `T0002` (in parallel) — Protocol/token/PID primitives (`harbor-pty`, `harbor-terminal`) and `[resume]` config/trust/path policy (`harbor-config`).
2. `T0003` — `harbor-server` record lifecycle, secure `resume-records.json` persistence, policy-gated token injection, interactive `pwsh` 7.3+ executor, and `allowlist` auto-resume.
3. `T0004` — `harbor-ipc` v15 DTOs, `app.resume-sessions`, `In-Window Confirmation Overlay` review UI, and optional `Quick Save` prefill.
4. `T0005` — E2E tests, live Windows ConPTY `pi` verification, bilingual docs, and full workspace quality gates.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-osc7577-parser-mac-verification-and-token-injection.md](./T0001-osc7577-parser-mac-verification-and-token-injection.md) | Per-PTY CSPRNG `OSC7577_TOKEN` injection/redaction, Windows Job-Object/start-time/CWD helpers, strict OSC 7577 v0.6 parser with plain SHA-256 verification, Ignore-vs-Reject events, and reset immunity |
| T0002 | [T0002-resume-config-trust-policy-and-instance-state-paths.md](./T0002-resume-config-trust-policy-and-instance-state-paths.md) | `[resume]` TOML settings, trust/allowlist evaluator with `suspected_credentials` guard, misleading-Unicode display escaper, and isolated `resume-records.json` path helpers |
| T0003 | [T0003-server-record-lifecycle-secure-persistence-and-shell-resume-executor.md](./T0003-server-record-lifecycle-secure-persistence-and-shell-resume-executor.md) | Server-side PID-validated record tracker, atomic user-DACL/SID-bound `resume-records.json` store, policy-gated token injection, interactive `pwsh` 7.3+ verbatim-`argv` executor, and `allowlist` auto-resume |
| T0004 | [T0004-ipc-v15-resume-confirmation-ui-and-quick-save-integration.md](./T0004-ipc-v15-resume-confirmation-ui-and-quick-save-integration.md) | `harbor-ipc` v15 resume DTOs/actions (token-free), `app.resume-sessions`, `In-Window Confirmation Overlay` review UX, and optional `Quick Save` prefill |
| T0005 | [T0005-end-to-end-pi-conpty-verification-and-bilingual-docs.md](./T0005-end-to-end-pi-conpty-verification-and-bilingual-docs.md) | E2E restart/isolation/policy tests, live Windows ConPTY `pi` verification, bilingual docs updates, and passing workspace quality gates |
