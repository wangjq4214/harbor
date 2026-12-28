# OSC 7577 Program Resume Protocol and Trust Policy

**Status:** Active
**Date:** 2026-12-22
**Applies to:** `crates/harbor-terminal/src/parser/osc7577.rs`, `crates/harbor-pty/src/`, `crates/harbor-config/src/resume.rs`, `crates/harbor-server/src/resume_state.rs`, `crates/harbor-server/src/resume_executor.rs`
**Enforced by:** `crates/harbor-terminal/src/parser/osc7577.rs`, `crates/harbor-config/src/resume.rs`, `crates/harbor-server/src/workspace/tests.rs`
**Revisit when:** OSC 7577 spec version advances beyond v0.6 or resume support expands to WSL/SSH/non-pwsh execution.

## Context

GitHub Issue [#292](https://github.com/wangjq4214/harbor/issues/292) requests support for the open **Program Resume Protocol (OSC 7577)** ([v0.6, 2026-12-01](https://www.superlogical.com/rex/docs/build/program-resume)) so interactive TUI applications and coding agents (such as `pi` and Neovim) can securely report how Harbor should resume them after a daemon/application restart or crash.

Harbor already provides:
- A stateful resident `harbor-server.exe` owning `harbor-pty` child processes, Windows Job Objects (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), VT parsing, and terminal state across GUI detach/reattach ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)).
- A GPU-independent terminal core ([ADR 0045](./0045-gpu-independent-terminal-core-boundary.md)) whose ordinary OSC parser buffer (`MAX_OSC_BYTES = 4096`) exceeds the OSC 7577 minimum sequence length (`2048` bytes).
- Isolated per-mode local state persistence (`tab-groups.json`) across Installed, Portable (`harbor.portable`), debug-dev, and named-instance modes ([ADR 0057](./0057-windows-installation-and-portable-isolation.md), [ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0131](./0131-dev-and-named-instance-server-isolation.md)).
- An in-window liquid-glass confirmation overlay participating in `PopupSlot` exclusivity behind `Confirmation Input Gate` ([ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md)).
- Quick Save preset review and credential-guard rules (`suspected_credentials`) in `harbor-config` ([ADR 0110](./0110-last-recognized-agent-launch-with-original-arguments.md)).
- Agent progress/status protocols including `OSC 7501` ([ADR 0127](./0127-agent-progress-status-notifications-and-attention-navigation.md)).

Because workspace layout persistence and session restoration ([#250](https://github.com/wangjq4214/harbor/issues/250)) is not yet implemented, OSC 7577 needs a standalone, crash-safe persistence and explicit restore boundary that `#250` can consume directly later.

Note: Issue #292's summary loosely mentions `hmac`; the authoritative OSC 7577 v0.6 specification defines `mac` as a plain SHA-256 digest (`SHA-256(body_before_mac + ":" + token)`), **not** RFC 2104 HMAC.

## Decision

1. **Strict OSC 7577 v0.6 authentication and Ignore-vs-Reject lifecycle:**
   - Generate a fresh per-PTY CSPRNG `OSC7577_TOKEN` (22–64 chars of `[A-Za-z0-9_-]`; default 32 random bytes base64url = 43 chars / 256 bits) after stripping any inherited `OSC7577_TOKEN` from Harbor's parent environment. Never log, format in `Debug`, export in diagnostics bundles, or transmit the token over `harbor-ipc`.
   - Verify `mac` strictly as lowercase 64-hex `SHA-256(body_before_mac + ":" + token)` (with `mac` as the final key) before decoding or validating other keys. Ignore `?` bodies.
   - Enforce the `±60s` clock window and monotonic per-`pid` timestamps. Sequences failing `mac`, missing `mac`, `mac` not last, missing/unrepresentable/stale/rolled-back `time`, or truncated/over-limit sequences are **ignored** with zero mutation to existing records.
   - Sequences that pass `mac` and `time` verification but fail syntax, duplicate-key, base64, UTF-8, control-character, Windows absolute-path/bare-command, `need`, size-limit, or policy checks are **rejected**, clearing all stored records owned by that `pid`.
   - Unauthenticated VT sequences (`RIS`, `DECSTR`, alternate-screen transitions, display/scrollback erase, `OSC 133`) **must not** clear resume records. Clear records only on authenticated `clear=1`, rejected report for the same `pid`, owning process exit (after a short shutdown grace window), or explicit user tab/pane close.
2. **Explicit `[resume]` trust policy with safe-by-default confirmation:**
   - Configure `[resume]` in `config.toml` with `policy = "confirm" | "allowlist" | "deny"` (default `"confirm"`), explicit `trusted_programs` allowlist rules, and `allow_elevated` (default `false`). Never mutate user `config.toml` automatically.
   - When `policy = "deny"` (or when Harbor runs elevated/Administrator without `allow_elevated = true`), omit `OSC7577_TOKEN` injection and refuse automatic resumption.
   - Always block arguments matching `suspected_credentials` from automatic allowlist resume and surface explicit warnings in confirmation/Quick Save UI.
   - Escape misleading Unicode characters (including bidi overrides such as RLO and zero-width/format characters) before rendering any resume command preview.
   - Never retry a resume record automatically after a failed launch or mid-start failure.
3. **Local Windows interactive-shell execution and Job-Object PID tracking:**
   - Scope v1 resume support strictly to local Windows sessions (excluding SSH and WSL).
   - Validate reported `pid` ownership against the session's Windows Job Object (`IsProcessInJob`) and record process start time (`GetProcessTimes`) to prevent PID-reuse confusion, retaining a ~2-second exit grace window so processes exiting just before server shutdown remain resumable and preferring ancestor records over descendants when multiple records exist.
   - Execute resumed commands inside the user's default interactive shell (`pwsh` 7.3+ preferred, staying in the interactive shell after the resumed program exits) using verbatim argument splatting (`$PSNativeCommandArgumentPassing = 'Standard'` and `Get-Command -CommandType Application,ExternalScript`), with zero shell string interpolation and refusing `.cmd`/`.bat` shims that cannot preserve `argv` verbatim.
   - Follow the spec `cwd` priority: (1) report `cwd` (abort resuming that record if missing at restore time), (2) owning process CWD captured from the OS at report acceptance, (3) default launch directory. Do **not** trust unauthenticated `OSC 7` / `OSC 9;9` for resume CWD.
4. **Standalone crash-safe `resume-records.json` persistence designed for `#250` reuse:**
   - Persist accepted records and removals atomically on change (save-on-write, not only on shutdown) to `resume-records.json` isolated alongside `tab-groups.json` across Installed, Portable (`harbor.portable`), debug-dev, and named-instance modes ([ADR 0057](./0057-windows-installation-and-portable-isolation.md), [ADR 0131](./0131-dev-and-named-instance-server-isolation.md)).
   - Protect `resume-records.json` with a current-user-only Windows DACL and verify the stored owner user SID before resuming; discard records owned by a different user.
   - Discard records on intentional user tab/pane close; retain them across explicit server quit, crash, or reboot so future `#250` workspace persistence can reuse the same store and resume executor directly.
5. **IPC v15 confirmation UX and optional Quick Save integration:**
   - Bump `harbor-ipc` `PROTOCOL_VERSION` from `14` to `15` to expose pending resume records and confirm/discard/resume actions without ever transmitting `OSC7577_TOKEN`.
   - Expose `app.resume-sessions` in the Command Palette and show pending-resume review on attach/startup via the existing `In-Window Confirmation Overlay` inside `PopupSlot` gated by `Confirmation Input Gate` ([ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md)).
   - Allow verified local `OSC 7577` resume records to optionally prefill `Quick Save` drafts while enforcing the existing review and credential rules ([ADR 0110](./0110-last-recognized-agent-launch-with-original-arguments.md)).

## Alternatives Rejected

- **RFC 2104 HMAC verification:** Rejected because OSC 7577 v0.6 explicitly specifies plain `SHA-256(body_before_mac + ":" + token)` so shell/CLI tools can compute it via stdin without exposing the token on a command line.
- **Direct `CreateProcessW` without an interactive shell host:** Rejected because startup files (`PATH`, shell initialization) would be skipped and users would have no interactive shell to return to when the resumed program exits or suspends.
- **Default-`deny` (no token injected by default):** Rejected because it prevents out-of-the-box discovery and testing with `pi` and other OSC 7577 programs without manual TOML edits, while default `"confirm"` preserves safety against unprompted execution.
- **Built-in hardcoded auto-resume allowlist (e.g., auto-running `pi`/`nvim` without opt-in):** Rejected because executing arbitrary arguments (even for known binaries) without user confirmation or explicit allowlist rules weakens the security boundary.
- **Folding `#250` workspace layout persistence into `#292`:** Rejected to keep scope bounded; standalone `resume-records.json` provides end-to-end value immediately while exposing a clean interface for `#250`.
- **Using `OSC 7` / `OSC 9;9` as resume CWD fallback:** Rejected because those sequences are unauthenticated and can be spoofed by untrusted output.
- **Clearing resume records on `RIS` / `DECSTR`:** Rejected because OSC 7577 v0.6 forbids unauthenticated VT sequences from altering resume state.

## Consequences

- Interactive local Windows TUI apps and coding agents (e.g., `pi`, Neovim) can securely register and resume sessions across Harbor restarts today, without waiting for `#250`.
- `harbor-ipc` advances `PROTOCOL_VERSION` `14 -> 15`, requiring coordinated updates to `harbor-server` and `harbor`.
- Resumed commands never execute silently without explicit user confirmation or matching `[resume]` allowlist configuration, and `OSC7577_TOKEN` never leaves the child PTY environment.
- Future `#250` workspace layout persistence can attach directly to `resume-records.json` and the server-side resume executor without re-implementing parsing, verification, persistence, or trust policy.
