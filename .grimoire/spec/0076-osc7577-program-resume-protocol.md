# OSC 7577 Program Resume Protocol

**Spec ID:** 0076
**Status:** Implemented (commit 5d078c47, PR #346); live Windows ConPTY verification outstanding
**Date:** 2026-12-22
**Sources:** [Issue #292](https://github.com/wangjq4214/harbor/issues/292), [ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md)

## Implemented Contract Summary

Per-PTY `OSC7577_TOKEN` injection and strict non-disclosure/redaction, OSC 7577 v0.6 plain SHA-256 verification with Ignore-vs-Reject and VT-reset immunity, `[resume]` trust policy (`confirm` / `allowlist` / `deny`, `allow_elevated = false`, `suspected_credentials` guard, misleading-Unicode display escaping), Job-Object PID/start-time validation with a ~2s exit grace window, isolated current-user-DACL `resume-records.json` persistence, interactive `pwsh` 7.3+ verbatim-`argv` execution (refusing `.cmd`/`.bat` shims), IPC v15 `In-Window Confirmation Overlay` / `app.resume-sessions`, and optional Quick Save draft prefill are implemented across `harbor-pty`, `harbor-terminal`, `harbor-config`, `harbor-server`, `harbor-ipc`, `harbor-app`, `harbor-app-ui`, and `src/`. User and protocol contracts are documented in [vt.md](../../docs/terminal/vt.md), [security.md](../../docs/terminal/security.md), [configuration.md](../../docs/app/configuration.md), and [commands.md](../../docs/app/commands.md) (plus `docs/zh-CN/` mirrors); architectural rationale and domain definitions live in [ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md) and [CONTEXT-terminal-protocol.md](../CONTEXT-terminal-protocol.md#osc-7577-program-resume-protocol).

## Outstanding Manual Verification

Automated unit, integration, and E2E tests cover parser vectors, authentication, lifecycle, policy gating, persistence isolation, and IPC v15 token non-leakage. The following live verification remains pending:

- Live Windows ConPTY verification with `pi` emitting OSC 7577 confirming resumed session continuity across server restart, clean `clear=1` discard, and interactive `pwsh` retention after the resumed program exits.
