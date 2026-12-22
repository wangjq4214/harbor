# OSC 7577 Parser, SHA-256 Verification, and Per-PTY Token Injection

**Ticket ID:** T0001
**Source:** [Spec 0076](../../spec/0076-osc7577-program-resume-protocol.md), [ADR 0133](../../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md), GitHub Issue [#292](https://github.com/wangjq4214/harbor/issues/292)
**Status:** Done

## Goal

Provide the low-level protocol and PTY primitives for OSC 7577 v0.6: per-PTY CSPRNG `OSC7577_TOKEN` injection/redaction and Windows process-ownership helpers in `harbor-pty`, plus strict OSC 7577 parsing, plain `SHA-256` verification, Ignore-vs-Reject event emission, and VT-reset immunity in `harbor-terminal`.

## Affected Surfaces

- `crates/harbor-pty/src/lib.rs` (`ShellCommand`, redacted `Debug`, optional token injection policy/control)
- `crates/harbor-pty/src/windows.rs` (CSPRNG token generation, stripping inherited `OSC7577_TOKEN` in `build_environment_block_from`, Windows `IsProcessInJob`, `GetProcessTimes`, and OS process CWD capture helpers)
- `crates/harbor-terminal/src/parser/osc.rs` (routing `b"7577"`)
- `crates/harbor-terminal/src/parser/osc7577.rs` (new strict OSC 7577 v0.6 parser & plain SHA-256 verifier)
- `crates/harbor-terminal/src/types.rs` (typed `TerminalOutputEvent` variants for accepted/cleared/rejected-owner reports; redacted `Debug`)
- `crates/harbor-terminal/src/screen/` / terminal session wiring (carrying session token without exposing it in `Debug`, and ensuring `RIS`/`DECSTR`/alt-screen/erase/`OSC 133` do not clear resume state)

## Approach

- Follow the OSC 7577 v0.6 grammar strictly (`body := pair (":" pair)* ":mac=" hex`, `mac` last, `?` reserved/ignored).
- Verify `mac` as lowercase 64-hex plain **`SHA-256(body_before_mac + ":" + token)`** (not RFC 2104 HMAC) before decoding/validating other keys.
- Emit distinct Ignore (no event / no mutation) vs Reject-owner (`pid` passed `mac` and `time` checks but failed syntax/base64/UTF-8/control-char/Windows-path/`need`/limits) outcomes, plus Accept and Clear (`clear=1`) events.
- Enforce `±60s` clock window and monotonic per-`pid` timestamp checks (injectable clock helper for deterministic unit tests).
- Validate Windows absolute paths (`C:\...`, `C:/...`, `\\server\share\...`) and bare command names (no `/`, `\`, drive letter, or leading `-`), rejecting `\foo`, `/foo`, `C:foo`, `/C:/...`, and relative paths.
- Reuse Harbor's existing `MAX_OSC_BYTES = 4096` cap (`crates/harbor-parser/src/core.rs`) without expanding ordinary OSC limits.
- Keep `OSC7577_TOKEN` strictly redacted in all `Debug`, `Display`, and log outputs.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** `T0003` (server record lifecycle and executor depend on verified events, token injection, and PID/CWD helpers).
- **Coordination risks:** Independent of `T0002` (`harbor-config`); can run in parallel.

## Acceptance

- [ ] `harbor-pty` strips any inherited `OSC7577_TOKEN`, generates a unique CSPRNG token (`22..=64` chars of `[A-Za-z0-9_-]`; default 43-char base64url) per spawned local PTY when enabled, omits it when disabled, and never leaks it in `Debug` or logs.
- [ ] Windows helpers expose Job-Object membership (`IsProcessInJob`), process creation time (`GetProcessTimes`), and OS working-directory lookup for a candidate `pid`.
- [ ] `harbor-terminal` parses and verifies all official OSC 7577 v0.6 valid and invalid test vectors (with `dummy-token-replace-me`: Neovim set/clear, lazygit with `cwd`, wrapper example).
- [ ] Unit tests prove: forged/missing/non-final `mac`, `time` outside `±60s`, per-`pid` monotonic rollback, `?`, and `> 4096`-byte sequences are **ignored** with zero mutation; post-MAC/time malformed, duplicate-key, `argv`+`clear`, invalid base64/padding, invalid UTF-8, C0/DEL/C1 control-char, relative/bad-Windows-path, and unsupported `need` payloads emit **reject-owner** for that `pid`.
- [ ] Unit tests prove `64`+ `argv` elements within `4096` bytes succeed, unknown keys without `need` are ignored, and `RIS`/`DECSTR`/alt-screen/erase/`OSC 133` do not clear resume state.

## Out of Scope

- TOML `[resume]` configuration or allowlist matching (`T0002`).
- Disk persistence (`resume-records.json`) or interactive `pwsh` resume execution (`T0003`).
- IPC DTOs, UI confirmation overlays, or Quick Save integration (`T0004`).
- Modifying `MAX_OSC_BYTES` or adding non-local SSH/WSL token handling.
