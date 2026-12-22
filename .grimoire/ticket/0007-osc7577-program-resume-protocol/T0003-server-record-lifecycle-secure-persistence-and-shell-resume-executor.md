# Server Record Lifecycle, Secure Persistence, and Interactive Shell Executor

**Ticket ID:** T0003
**Source:** [Spec 0076](../../spec/0076-osc7577-program-resume-protocol.md), [ADR 0133](../../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md), GitHub Issue [#292](https://github.com/wangjq4214/harbor/issues/292)
**Status:** Done

## Goal

Implement `harbor-server`'s authoritative OSC 7577 record tracker, policy-gated token injection, crash-safe current-user-DACL/SID-bound `resume-records.json` persistence (reusable by `#250`), interactive `pwsh` 7.3+ verbatim-`argv` resume executor, and `allowlist` auto-resume on server start.

## Affected Surfaces

- `crates/harbor-server/src/resume_state.rs` (new atomic `resume-records.json` persistence with current-user-only Windows DACL, reparse-point rejection, owner user SID check, and clean `#250`-reusable store API)
- `crates/harbor-server/src/resume_executor.rs` (new interactive `pwsh` 7.3+ verbatim-`argv` launch builder, `.cmd`/`.bat` shim rejection, spec `cwd` priority, and non-retry failure handling)
- `crates/harbor-server/src/workspace.rs` & `crates/harbor-server/src/workspace/session.rs` (policy-gated `OSC7577_TOKEN` injection on local spawns, draining OSC 7577 terminal events, Job-Object + start-time PID validation, ~2s exit grace window, ancestor-over-descendant selection, clean-close discard vs quit/crash retention)
- `crates/harbor-server/src/runtime.rs` (loading `resume-records.json` on startup, triggering `allowlist` auto-resume, holding pending confirmation records, and clearing expired exited-process records past grace window)
- `crates/harbor-server/src/workspace/tests.rs` (or dedicated `resume` integration tests)

## Approach

- Omit `OSC7577_TOKEN` injection (and refuse auto-resumption) when `[resume].policy = "deny"` or when the server runs elevated (Administrator) without `[resume].allow_elevated = true`.
- When an accepted report arrives, validate `pid` membership in the session's Job Object (`IsProcessInJob`), record process creation time (`GetProcessTimes`), and capture the owning process's OS working directory as fallback #2 (never reading unauthenticated `OSC 7`/`OSC 9;9`).
- Persist every record acceptance, rejection removal, `clear=1`, clean close, or failed-launch discard atomically to `resume-records.json` immediately using a temp file with current-user-only Windows DACL and reparse-point rejection (reusing patterns from `group_state.rs` and `profile_save.rs`).
- On startup, discard any stored record whose owner Windows user SID does not match the current user; retain records whose owning process exited within the ~2s grace window before prior shutdown; prefer ancestor over descendant records when multiple exist for one session.
- Execute resumed commands in a new local interactive `pwsh` 7.3+ tab (mirroring `project_launch.rs` safe-argument pattern: `$PSNativeCommandArgumentPassing = 'Standard'`, `Get-Command -CommandType Application,ExternalScript`, rejecting `.cmd`/`.bat` shims, array splatting `@a` with zero string interpolation, staying open in interactive shell on exit).
- Follow spec `cwd` priority: (1) report `cwd` (abort resuming that record if missing/inaccessible; never fall back), (2) captured OS process CWD, (3) default launch directory.
- Mark/remove any record whose resume launch fails so subsequent restarts never retry it automatically.

## Dependencies and Coordination

- **Blocked by:** `T0001` (verified OSC 7577 events, token injection, Job-Object/start-time/CWD helpers) and `T0002` (`[resume]` settings, trust evaluator, and isolated `resume-records.json` path).
- **Blocks:** `T0004` (IPC v15 confirmation actions and Quick Save prefill consume the server store and executor).
- **Coordination risks:** Keep the `resume_state` and `resume_executor` APIs decoupled from IPC DTOs so both `T0004` and future `#250` can call them directly.

## Acceptance

- [ ] Local spawns omit `OSC7577_TOKEN` when `policy = "deny"` or elevated without `allow_elevated = true`; non-elevated default `confirm` spawns inject a unique token per session.
- [ ] Server tracks accepted records with Job-Object + start-time validation, clears on `clear=1` / reject-owner / clean tab-or-pane close / owner exit (after ~2s grace window), prefers ancestors over descendants, and leaves records intact across `RIS`/`DECSTR`.
- [ ] `resume-records.json` is written atomically on every change with current-user-only Windows DACL, rejects reparse points, discards foreign-SID records on load, and uses the isolated path matching `tab-groups.json`.
- [ ] Interactive `pwsh` 7.3+ resume executor passes metacharacter/empty/quoted `argv` verbatim without shell evaluation, stays in the interactive shell on exit, refuses `.cmd`/`.bat` shims, aborts on missing explicit report `cwd`, and never retries a failed record.
- [ ] When `policy = "allowlist"`, startup auto-resumes matching credential-free records and holds non-matching/credential-bearing records as pending.
- [ ] Integration tests in `crates/harbor-server` cover lifecycle, grace window, persistence/DACL/SID, elevation gate, shim rejection, missing `cwd`, verbatim `argv`, and non-retry semantics.

## Out of Scope

- IPC protocol version bump, confirmation overlay UI, or Command Palette integration (`T0004`).
- Workspace layout persistence (`#250`).
- WSL or SSH resume execution.
