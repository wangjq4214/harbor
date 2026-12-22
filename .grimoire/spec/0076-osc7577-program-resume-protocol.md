# OSC 7577 Program Resume Protocol

**Spec ID:** 0076
**Status:** Implemented
**Date:** 2026-12-22
**Sources:** GitHub Issue [#292](https://github.com/wangjq4214/harbor/issues/292), Program Resume Protocol (OSC 7577) v0.6 (2026-12-01, `https://www.superlogical.com/rex/docs/build/program-resume`), `grimoire-refine` conversation handoff (2026-12-22), [ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md), [ADR 0110](../adr/0110-last-recognized-agent-launch-with-original-arguments.md), [ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md), [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md); affected surfaces: `crates/harbor-pty/src/{lib.rs,windows.rs}`, `crates/harbor-parser/src/core.rs`, `crates/harbor-terminal/src/{parser/osc.rs,types.rs}`, `crates/harbor-config/src/{lib.rs,parse.rs,paths.rs,project.rs}`, `crates/harbor-server/src/{group_state.rs,profile_save.rs,runtime.rs,workspace.rs,workspace/session.rs,workspace/project_launch.rs}`, `crates/harbor-ipc/src/{lib.rs,protocol.rs}`, `crates/harbor-app/`, `crates/harbor-app-ui/`, `src/`, `tests/client_server_e2e.rs`, `docs/terminal/{vt.md,security.md}`, `docs/app/{configuration.md,commands.md}`, and `docs/zh-CN/` mirrors.

## Requirements

1. **Per-session `OSC7577_TOKEN` lifecycle and strict non-disclosure:**
   - Harbor generates a distinct, cryptographically secure random `OSC7577_TOKEN` per spawned local PTY session (`22..=64` ASCII characters from `[A-Za-z0-9_-]`; default 32 random bytes base64url-encoded = 43 characters = 256 bits).
   - Before injecting `OSC7577_TOKEN`, strip any inherited `OSC7577_TOKEN` from Harbor's parent process environment so child sessions never share or inherit a parent multiplexer token.
   - Omit `OSC7577_TOKEN` injection when `[resume].policy = "deny"` or when the server/process runs elevated (Administrator) without explicit `[resume].allow_elevated = true`.
   - Two panes or restarted sessions never share a token.
   - `OSC7577_TOKEN` must never appear in logs, traces, `Debug` output, diagnostics bundles, persisted state files, or `harbor-ipc` messages.

2. **Strict OSC 7577 v0.6 parsing, authentication, and Ignore-vs-Reject semantics:**
   - Accept `OSC 7577 ; body ST` (`ESC \` or `BEL` terminated) within Harbor's existing ordinary OSC cap (`MAX_OSC_BYTES = 4096` bytes in `crates/harbor-parser/src/core.rs`), exceeding the spec minimum (`2048` bytes total length and `64` `argv` elements).
   - Syntax strictly follows `body := pair (":" pair)* ":mac=" hex`, `pair := key "=" value`, `key := [a-z]+`, `value := [A-Za-z0-9_.,+/=-]*`, `hex := [0-9a-f]{64}`. Body `?` is reserved and ignored.
   - Authenticate `mac` before decoding or validating other keys as lowercase 64-hex plain **`SHA-256(body_before_mac + ":" + token)`** (explicitly **not** RFC 2104 HMAC). `mac` must be the final key.
   - Required keys: `pid` (`[1-9][0-9]*`), `time` (`[1-9][0-9]*`, seconds since Unix epoch), `mac` (`[0-9a-f]{64}`, last). Exactly one of `argv` (comma-separated standard base64 of UTF-8 text; optional valid padding; empty elements allowed except index `0`) or `clear=1`. Optional keys: `cwd` (single base64 UTF-8 absolute path) and `need` (comma-separated key names required to be implemented). Unknown keys must be ignored unless listed in `need`.
   - Reject decoded `argv`/`cwd` bytes that are invalid UTF-8 or contain control characters (`U+0000..=U+001F`, `U+007F`, `U+0080..=U+009F`).
   - Validate Windows path semantics: `argv[0]` must be a nonempty bare command name (no `/`, `\`, or drive letter, and not starting with `-`) or an absolute Windows path (`C:\...`, `C:/...`, or UNC `\\server\share\...`). Reject `\foo`, `/foo`, `C:foo`, `/C:/...`, and relative paths. `cwd` must be an absolute path under the same rules.
   - **Ignore** (zero mutation to any existing record): missing `mac`, `mac` mismatch, `mac` not last, missing/unrepresentable `time`, `time` differing from the system clock by more than `±60s`, `time` earlier than the last accepted report for the same `pid`, `?` body, or truncated/over-parser-limit sequence.
   - **Reject** (MUST remove all stored records owned by that `pid`): any report that passes `mac` and `time` verification but fails syntax, duplicate key, missing required key, mutually exclusive `argv`/`clear`, base64/padding, UTF-8, control characters, path validation, unsupported `need` key, element-count/size limits, or policy validation. (A report with an unrepresentable `pid` has no owner to remove.)
   - **VT reset immunity:** Unauthenticated terminal sequences (`RIS`, `DECSTR`, alternate-screen transitions, display/scrollback erase, `OSC 133`) must **not** remove or mutate stored OSC 7577 records.

3. **`[resume]` configuration and trust policy (`harbor-config`):**
   - Add an explicit `[resume]` table in `config.toml` with:
     - `policy`: `"confirm"` (default), `"allowlist"`, or `"deny"`.
     - `allow_elevated`: boolean (default `false`). When Harbor runs elevated/Administrator and `allow_elevated` is `false`, omit token injection and refuse auto-resumption.
     - `trusted_programs`: explicit list of allowlist entries matching program name/path (and optional allowed argument constraints) eligible for automatic resume when `policy = "allowlist"`.
   - Follow Harbor's established config semantics: startup recovers invalid recognized fields independently with diagnostics; manual/watched reload validates and commits atomically without mutating user `config.toml`.
   - Always run `suspected_credentials` screening (`crates/harbor-config/src/project.rs`) on decoded `argv`: arguments matching credential patterns are never eligible for automatic allowlist resume and must surface a warning in confirmation and Quick Save flows.
   - Provide a shared display-escaping helper that escapes misleading Unicode characters (including bidi overrides such as RLO/LRO/PDF/RLI/LRI/PDI and zero-width/format characters) before showing any resume command in UI.

4. **`harbor-server` record ownership, lifecycle, and crash-safe persistence:**
   - Track verified records per local Windows session in `harbor-server`. Validate reported `pid` ownership against the session's Windows Job Object (`IsProcessInJob`) and capture the process creation time (`GetProcessTimes`) to defend against PID reuse.
   - Clear records when: (a) authenticated `clear=1` arrives for that `pid`, (b) a post-MAC/time rejected report arrives for that `pid`, (c) the owning process exits (retaining a ~2-second exit grace window so processes exiting just before server shutdown remain resumable), or (d) the user intentionally closes the tab or pane.
   - When multiple valid records exist in the same session, prefer an ancestor process's record over its descendant's record.
   - Persist accepted records and removals atomically on every change (not solely at shutdown) to `resume-records.json` isolated alongside `tab-groups.json` ([ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md), [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md)):
     - Installed release: `~/.harbor/resume-records.json`
     - Portable (`harbor.portable`): `<exe-dir>/resume-records.json`
     - Debug-dev / named instance: `~/.harbor/instances/<instance-key>/resume-records.json`
   - Protect `resume-records.json` with a current-user-only Windows DACL (rejecting symlinks/reparse points on read/write) and store the owning Windows user SID; on load, discard any record belonging to a different user SID.
   - Retain records across explicit server quit, crash, or OS reboot. Expose a clean store/executor boundary reusable by future `#250` workspace layout persistence.
   - **Non-retry on failure:** Once a resume launch attempt fails (spawn error, missing `cwd`, shim rejection, or mid-start failure), mark/remove it so it is not retried automatically on subsequent restarts.

5. **Local Windows interactive-shell command execution:**
   - Support local Windows sessions only in v1 (excluding SSH and WSL).
   - Execute resumed commands inside the user's default interactive shell (`pwsh` 7.3+ preferred), keeping the interactive shell open after the resumed program exits or suspends.
   - Resolve bare command names via `Get-Command -CommandType Application,ExternalScript` on the new shell's `PATH` (not shell aliases, functions, or builtins). Refuse `.cmd` and `.bat` shims because they cannot preserve `argv` verbatim.
   - Pass every element of `argv` verbatim as an individual argument using PowerShell array splatting with `$PSNativeCommandArgumentPassing = 'Standard'`, with zero shell source interpolation of argument text (e.g., `$(...)`, `;`, quotes remain literal data).
   - Follow the spec `cwd` priority: (1) report `cwd` key (if present and missing/inaccessible at resume time, **do not** resume that record), (2) owning process OS working directory captured when the report was accepted, (3) Harbor's default launch directory. Never use unauthenticated `OSC 7` / `OSC 9;9` as resume CWD.

6. **IPC v15 confirmation UX, inspection, and optional Quick Save integration:**
   - Bump `harbor-ipc` `PROTOCOL_VERSION` from `14` to `15` to transfer pending resume record summaries (ID, escaped command preview, argument count, `cwd`, timestamp, trust/credential flags, reason) and user actions (`Resume`, `ResumeAll`, `Discard`, `DiscardAll`) without ever transmitting `OSC7577_TOKEN`.
   - Register `app.resume-sessions` in the Command Palette to inspect and act on pending or saved resume records on demand.
   - On client attach/startup, when resumable records remain pending confirmation (not auto-resumed by `allowlist`), present them via the existing `In-Window Confirmation Overlay` inside `PopupSlot` gated by `Confirmation Input Gate` ([ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md)), showing escaped command text, resolved `cwd`, and any `suspected_credentials` warning.
   - When `policy = "allowlist"`, auto-resume only records matching an explicit `trusted_programs` rule that are free of `suspected_credentials` and pass elevation/SID/`cwd` checks; route all remaining valid records to confirmation (or surface why they were skipped).
   - Optionally allow a verified local `OSC 7577` record on an active session to prefill a `Quick Save` draft while preserving all `ADR 0110` user-review, conflict-safe write, and credential-handling guarantees.

7. **Documentation and bilingual parity:**
   - Update `docs/terminal/vt.md`, `docs/terminal/security.md`, `docs/app/configuration.md`, `docs/app/commands.md`, and their `docs/zh-CN/` mirrors ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)).

## Solution

Split the capability cleanly along Harbor's existing crate boundaries so terminal parsing stays GPU- and host-I/O-independent ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)), security policy and config parsing live in `harbor-config`, OS/process authority and persistence live in `harbor-pty` / `harbor-server`, and UI confirmation reuses `PopupSlot` + `In-Window Confirmation Overlay` over `harbor-ipc` v15.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Token & Windows process authority (`harbor-pty`) | `crates/harbor-pty/src/{lib.rs,windows.rs}` → `harbor-server`, `harbor-terminal` | Policy flag indicating whether to inject `OSC7577_TOKEN`; candidate `pid` | Per-PTY fresh CSPRNG token (stripped parent env, redacted `Debug`), Job-Object `IsProcessInJob` check, `GetProcessTimes` start timestamp, OS process CWD capture |
| Protocol parser & verifier (`harbor-terminal`) | `crates/harbor-terminal/src/parser/osc.rs` → `harbor-server` | Raw `OSC 7577` payload (`<= 4096` bytes), session token, current Unix time | Strict v0.6 parser, plain SHA-256 verification, `±60s` + per-`pid` monotonic check, typed Ignore / Reject-owner / Accept / Clear events; zero reset mutation |
| Config, trust & escaping (`harbor-config`) | `crates/harbor-config/src/{lib.rs,parse.rs,paths.rs,project.rs}` → `harbor-server`, `harbor-app-ui` | `[resume]` TOML table, decoded `argv`, config dir & instance key | `ResumeSettings` (`policy`, `trusted_programs`, `allow_elevated`), trust evaluator incorporating `suspected_credentials`, misleading-Unicode display escaper, isolated `resume-records.json` path helper |
| Record store & executor (`harbor-server`) | `crates/harbor-server/src/` → `harbor-pty`, `harbor-ipc` | Verified terminal events, session lifecycle, `[resume]` policy, restart trigger | PID-validated record tracker (~2s grace window, ancestor preference), atomic user-DACL + SID-bound `resume-records.json` store, interactive `pwsh` 7.3+ verbatim-`argv` executor (refusing `.cmd`/`.bat`), non-retry on failure |
| IPC v15 & Confirmation UI (`harbor-ipc`, `harbor-app`, `harbor-app-ui`, `src/`) | `harbor-server` ↔ `harbor` client | Pending record DTOs (token-free, escaped preview, warnings), `app.resume-sessions` | `PROTOCOL_VERSION = 15` handshake/messages, `In-Window Confirmation Overlay` in `PopupSlot` with `Confirmation Input Gate`, optional `Quick Save` draft prefill |

## End-to-End Tests

### Valid report and restart confirmation flow with `pi`
- **Given:** Default config (`policy = "confirm"`), a local Windows `pwsh` session receiving a unique `OSC7577_TOKEN`, and `pi` running inside it.
- **When:** `pi` emits a valid `OSC 7577` report with `pid`, current `time`, `argv`, optional `cwd`, and valid `SHA-256(body_before_mac + ":" + token)`, then `harbor-server` quits/restarts and the client attaches.
- **Then:** The pending record is loaded from `resume-records.json`, displayed in the `In-Window Confirmation Overlay` with escaped preview and `cwd`, and confirming spawns a new local interactive `pwsh` 7.3+ tab executing `pi` with verbatim `argv` (remaining in `pwsh` on exit).

### Explicit `allowlist` auto-resume
- **Given:** `[resume]` sets `policy = "allowlist"` with a `trusted_programs` rule matching `pi` (and no `suspected_credentials` in `argv`).
- **When:** `harbor-server` restarts with a persisted matching record for the same user SID and existing `cwd`.
- **Then:** Harbor resumes the session automatically without prompting; any non-matching or credential-bearing record still requires confirmation (never auto-runs).

### Forged MAC, stale timestamp, and monotonic rollback are ignored
- **Given:** An active session already holds a valid accepted resume record for PID `P` at time `T`.
- **When:** Output delivers (a) wrong `mac`, (b) missing `mac` or `mac` not last, (c) `time` outside `±60s`, (d) `time < T` for PID `P`, (e) `?`, or (f) an oversized (`> 4096` byte) sequence.
- **Then:** Every such sequence is ignored and the existing valid record for PID `P` remains intact.

### Post-MAC malformed report is rejected and clears owner's record
- **Given:** An active session holds a valid record for PID `P`.
- **When:** A report with a valid `mac` and `time` for PID `P` contains a relative `argv[0]` (`./run.sh`), relative `cwd`, invalid base64/padding, control characters, both `argv` and `clear=1`, or an unsupported `need` key.
- **Then:** The report is rejected and all records owned by PID `P` are removed both in memory and in `resume-records.json`.

### VT reset immunity vs explicit clearing
- **Given:** An active session holds a valid resume record for PID `P`.
- **When:** Unauthenticated `RIS`, `DECSTR`, alternate-screen swap, screen/scrollback erase, or `OSC 133` arrives.
- **Then:** The record remains unchanged. When authenticated `clear=1` arrives, PID `P` exits (past the ~2s grace window), or the user closes the tab/pane, the record is removed immediately and persisted as deleted.

### Missing report `cwd` aborts resume and failed launch is not retried
- **Given:** A persisted record includes an explicit `cwd` that has been deleted before restart.
- **When:** Auto-resume or user confirmation attempts to launch that record.
- **Then:** Resumption fails visibly without falling back to another directory, and the record is marked failed/discarded so subsequent restarts do not retry it.

### Credential guard and misleading-Unicode escaping
- **Given:** A verified record contains `argv` matching `suspected_credentials` (e.g., `--token=...`) or Unicode bidi override characters (e.g., `U+202E`).
- **When:** Evaluated under `allowlist` or displayed in the confirmation overlay / Quick Save.
- **Then:** Auto-resume is blocked, the overlay surfaces a credential warning, and misleading Unicode characters are visibly escaped.

### Elevation gate and `policy = "deny"`
- **Given:** Either `[resume].policy = "deny"` or the process runs elevated (Administrator) with `allow_elevated = false`.
- **When:** A local PTY session spawns.
- **Then:** `OSC7577_TOKEN` is absent from the child environment (even if set in Harbor's parent environment), and no resume record is accepted or auto-executed.

### Verbatim `argv` and `.cmd`/`.bat` shim rejection
- **Given:** A verified record contains shell metacharacters in arguments (e.g., `$(Write-Host pwn); echo hi`, quotes, empty string args) or resolves on `PATH` to a `.cmd`/`.bat` shim.
- **When:** Executed by the interactive `pwsh` 7.3+ resume executor.
- **Then:** Metacharacters arrive verbatim at the target executable without evaluation, and `.cmd`/`.bat` shims fail visibly without executing.

### Quick Save prefill and instance isolation
- **Given:** A dev/named or portable instance holds a verified local OSC 7577 record.
- **When:** `resume-records.json` is persisted and the user invokes Quick Save.
- **Then:** `resume-records.json` resides only in that instance's isolated path (never polluting `~/.harbor/resume-records.json`), and Quick Save may prefill from the verified record while enforcing `ADR 0110` review and credential checks.

## Decisions

- **Choice:** Standalone end-to-end resumption (`resume-records.json` + explicit `app.resume-sessions` / startup confirmation) rather than waiting for `#250`.
  - **Reason/source:** User decision (Q1) and [ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md); keeps `#292` deliverable independently while exposing reusable seams for `#250`.
- **Choice:** Default inject `OSC7577_TOKEN`, default `policy = "confirm"`, explicit `allowlist` / `deny`, `allow_elevated = false`, and `suspected_credentials` blocking auto-resume.
  - **Reason/source:** User decision (Q2) and [ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md); balances out-of-the-box discovery against safe execution.
- **Choice:** Local Windows sessions only (no SSH/WSL), executed verbatim inside interactive `pwsh` 7.3+ (refusing `.cmd`/`.bat` shims).
  - **Reason/source:** User decision (Q3) and [ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md); reuses the existing argument-preserving pattern in `crates/harbor-server/src/workspace/project_launch.rs`.
- **Choice:** Optional Quick Save draft prefill integration following `ADR 0110` rules.
  - **Reason/source:** User decision (Q4) and [ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md).
- **Choice:** Plain `SHA-256(body_before_mac + ":" + token)` and strict Ignore-vs-Reject / reset-immunity rules.
  - **Reason/source:** Official OSC 7577 v0.6 specification (2026-12-01); clarifies the loose `hmac` phrasing in Issue #292.

### Provisional assumptions (low-risk, reversible)
- Default token length is 32 CSPRNG bytes base64url-encoded (43 characters, 256 bits of entropy), within the spec's `22..=64` range.
- Exit grace window before server shutdown is ~2 seconds (`Duration::from_secs(2)`).
- PID validation uses Windows Job Object membership (`IsProcessInJob`) combined with process creation time (`GetProcessTimes`).
- Persistence filename is `resume-records.json` placed alongside `tab-groups.json`.
- Command Palette command ID is `app.resume-sessions` (unbound by default).

## Test Plan

- **Unit tests (`crates/harbor-terminal`, `crates/harbor-pty`):**
  - Official OSC 7577 v0.6 valid and invalid test vectors using token `dummy-token-replace-me` (Neovim set/clear, lazygit with `cwd`, wrapper script example).
  - Plain SHA-256 verification (forged MAC, missing MAC, non-final MAC), `±60s` clock skew, per-`pid` monotonic rollback, `?` body, `> 4096` byte overflow, `64+` `argv` elements, duplicate keys, mutually exclusive `argv`/`clear`, base64 padding edge cases, invalid UTF-8, C0/DEL/C1 control chars, Windows absolute/UNC vs rejected `\foo`, `/foo`, `C:foo`, `/C:/...`, relative paths, unknown keys vs `need` rejection, and `RIS`/`DECSTR`/alt-screen/`OSC 133` preservation.
  - Token generator entropy/alphabet/length, inherited-env stripping, `Debug`/redaction guarantees, and Job-Object PID/start-time helper tests.
- **Unit & integration tests (`crates/harbor-config`, `crates/harbor-server`):**
  - `[resume]` TOML parsing (startup field recovery vs atomic live reload), `allowlist` matching, `suspected_credentials` blocking, `allow_elevated` gating, misleading-Unicode display escaping, and isolated `resume-records.json` path resolution.
  - Record lifecycle (clear, reject-clears-owner, ancestor preference, PID exit grace window, clean-close discard vs quit/crash retention, non-retry on failed launch), DACL/SID check, reparse-point rejection, interactive `pwsh` 7.3+ verbatim-`argv` command construction, `.cmd`/`.bat` refusal, and `cwd` priority.
- **E2E tests (`tests/client_server_e2e.rs`):** Restart confirm flow, `allowlist` auto-resume, dev/portable `resume-records.json` isolation, IPC v15 token non-leakage, and Quick Save prefill.
- **Live manual verification:** Run `pi` emitting OSC 7577 under Windows ConPTY, restart Harbor, verify confirmation preview and resumed session continuity.
- **Repo quality gates:** `pwsh -NoProfile -File scripts/dev/check_quick.ps1`, relevant `cargo test` suites, and `cargo clippy --all-targets --all-features -- -D warnings`.

## Out of Scope

- Workspace tab/pane layout persistence and session tree reconstruction (tracked in `#250`).
- WSL and SSH program resumption in v1.
- Blind execution of unauthenticated OSC payloads, unapproved commands, or commands matching `suspected_credentials` without user confirmation.
- Forwarding `OSC7577_TOKEN` off-machine, logging it, exposing it in `Debug`/diagnostics, or sending it over `harbor-ipc`.
- Automatically modifying user `config.toml` or clearing resume records on `RIS`/`DECSTR`.
- Trusting unauthenticated `OSC 7` / `OSC 9;9` for resume working directory fallback.

## Future Evolution

- When `#250` (workspace layout persistence and session restoration) is implemented, `#250` can attach saved tab/pane layout identifiers to `resume-records.json` entries and invoke the existing server-side resume executor and confirmation/allowlist policy directly instead of creating a parallel mechanism.
- Future work may extend execution beyond local Windows `pwsh` (e.g., WSL `bash`) once transport-specific quoting, user/UID identity, and `cwd` verification contracts are defined.
