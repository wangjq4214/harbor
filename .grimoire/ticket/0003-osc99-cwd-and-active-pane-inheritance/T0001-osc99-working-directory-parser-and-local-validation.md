# OSC 9;9 Working-Directory Parser and Local Validation

**Ticket ID:** T0001
**Source:** [Spec 0070](../../spec/0070-osc99-cwd-and-active-pane-inheritance.md), GitHub Issue [#291](https://github.com/wangjq4214/harbor/issues/291), [ADR 0128](../../adr/0128-osc99-working-directory-and-active-pane-inheritance.md)
**Status:** Done

## Goal

Parse bounded `OSC 9;9;<path>` working-directory reports in `harbor-terminal` into the same `WorkingDirectoryMetadata` / `WorkingDirectoryReset` events as `OSC 7`, strictly reserving `9` / `9;...` so invalid payloads never fall back to `OSC 9` notifications, and verify compatibility with `harbor_pty::local_directory` local-path validation and handle pinning.

## Affected Surfaces

- `crates/harbor-terminal/src/parser/osc.rs` — route `osc9::Action::WorkingDirectory` to `Action::WorkingDirectory`.
- `crates/harbor-terminal/src/parser/osc9.rs` — reserve `b"9"` / `b"9;"` prefix, parse/normalize bounded `OSC 9;9` paths, emit `Action::WorkingDirectory` (Change/Reset), and unit tests.
- `crates/harbor-terminal/src/parser/osc7.rs` — reuse or share `Action` type / `MAX_PATH_BYTES` (2048) if helpful without altering `OSC 7` semantics.
- `crates/harbor-terminal/src/parser/osc_action_tests.rs` — end-to-end parser/handler tests for `OSC 9;9` + `OSC 7` coexistence, `BEL`/`ST` fragmentation, and `RIS` reset.
- `crates/harbor-terminal/src/types.rs` — update `WorkingDirectoryMetadata` doc comment to mention `OSC 9;9` alongside `OSC 7`.
- `crates/harbor-pty/src/local_directory.rs` — verify (and add focused tests if absent) that normalized `OSC 9;9` outputs pass local-path pinning while UNC/device/traversal/mapped-drive/reparse paths are rejected.

## Approach

- Follow the existing `b"4"` / `b"4;"` reservation pattern in `osc9.rs`: match `payload == b"9" || payload.starts_with(b"9;")` and never fall through to `Action::Notification`.
- For bare `b"9"` (no second semicolon), return `None` (consume-ignore).
- For `rest = payload.strip_prefix(b"9;")`:
  - If `rest.is_empty()`, return `WorkingDirectory(Reset)` (matching `OSC 7;`).
  - Strip one pair of matching outer double quotes if present; reject empty quoted `""`, unmatched quotes, or embedded quotes.
  - Enforce `<= 2048` byte limit on the unquoted payload before normalization, valid UTF-8, and no control characters (C0/DEL/C1).
  - Do **not** perform percent-decoding; preserve semicolons inside paths.
  - Accept Windows drive-letter absolute paths (`C:\...`, `C:/...`, `C:\`, `C:/`): normalize `\` → `/` and prefix `/` (`C:\Users\Alice` → `/C:/Users/Alice`, `C:\` → `/C:/`) with `host: None`.
  - Accept POSIX absolute paths starting with single `/` (rejecting `//...`) with `host: None`.
  - Reject relative paths, drive-relative paths (`C:foo`), UNC (`\\server\share`, `//server/share`), and Win32 device/extended paths (`\\?\...`, `\\.\...`).
- Keep `OSC 9;4` progress and `OSC 9;<message>` notifications unaffected.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0002 (server inheritance tests feed `OSC 9;9` into sessions), T0003 (terminal & security docs reflect exact delivered parser contract).
- **Coordination risks:** Reuse `osc7::Action` and `WorkingDirectoryMetadata` directly so T0002 does not need new terminal event variants or IPC changes.

## Acceptance

- [x] `OSC 9;9` parses unquoted and outer-double-quoted Windows drive paths (including drive roots, trailing slashes, spaces, Unicode, and semicolons) into normalized `WorkingDirectoryMetadata { host: None, path }`.
- [x] POSIX single-leading-slash paths parse into `WorkingDirectoryMetadata { host: None, path }`.
- [x] `OSC 9;9;` emits `WorkingDirectoryReset`; bare `OSC 9;9` and `OSC 9;9;""` are consume-ignored.
- [x] Malformed, oversized (`> 2048` bytes), control-char, invalid-UTF-8, unmatched/embedded-quote, relative, drive-relative, UNC, and Win32 device/extended `9;9;...` payloads are consume-ignored and never emit `TerminalOutputEvent::Notification`.
- [x] `OSC 9;9` and `OSC 7` coexist in `osc_action_tests.rs` across `BEL`/`ST` terminators and fragmented chunks; last valid report wins; malformed reports preserve prior valid state; `RIS` resets.
- [x] `harbor_pty::local_directory` accepts normalized valid local `OSC 9;9` outputs and rejects unsafe/remote/UNC/traversal/reparse forms.
- [x] `cargo test -p harbor-terminal -p harbor-pty` passes.

## Out of Scope

- Changes to `harbor-server` inheritance precedence (handled by T0002).
- `harbor-ipc` protocol changes or automatic shell profile rewriting.
- Documentation updates (handled by T0003).
