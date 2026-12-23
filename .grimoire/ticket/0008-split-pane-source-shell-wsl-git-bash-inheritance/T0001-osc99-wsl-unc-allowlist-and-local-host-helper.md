# OSC 9;9 WSL UNC Allowlist and Local Host Helper

**Ticket ID:** T0001
**Source:** [Spec 0079](../../spec/0079-split-pane-source-shell-wsl-git-bash-inheritance.md), [ADR 0136](../../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md), GitHub Issues [#302](https://github.com/wangjq4214/harbor/issues/302) and [#312](https://github.com/wangjq4214/harbor/issues/312)
**Status:** Done

## Goal

Allowlist `\\wsl.localhost\<distro>[...]` and `\\wsl$\<distro>[...]` in `OSC 9;9` parsing without falling back to `OSC 9` notifications, expose `is_local_host` from `harbor-pty`, and confirm `wsl.localhost` remains rejected by Win32 local directory validation.

## Affected Surfaces

- `crates/harbor-terminal/src/parser/osc9.rs` — add `parse_wsl_unc_path` and focused parser tests.
- `crates/harbor-pty/src/local_directory.rs` — change `is_local_host` visibility to `pub` and add rejection tests for `wsl.localhost`.
- `crates/harbor-pty/src/lib.rs` — re-export `is_local_host` alongside existing `local_directory` exports.

## Approach

- Reuse the bounded WSL UNC parsing logic from `bd55a136` in `osc9.rs`: case-insensitive `\\wsl.localhost\` and `\\wsl$\` prefixes, rejecting empty/`.`/`..`/forbidden-char distro names and `.`/`..` traversal segments, normalizing to `WorkingDirectoryMetadata { host: Some("wsl.localhost"), path: "/<distro>[/...]" }`.
- Keep `native_local_path` and `local_directory` rejecting `host = Some("wsl.localhost")` so WSL UNC paths are never treated as Win32 local directories.
- Do not introduce any reparse-point changes (owned by `#311`).

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** `T0002` (requires normalized `wsl.localhost` metadata and `harbor_pty::local_directory::is_local_host`).
- **Coordination risks:** `crates/harbor-pty/src/local_directory.rs` is also modified by `#311`; keep this diff minimal (visibility change + `wsl.localhost` rejection test only) for clean rebase/merge.

## Acceptance

- [x] `OSC 9;9` parses valid `\\wsl.localhost\<distro>[...]` and `\\wsl$\<distro>[...]` (case-insensitive, optional matching outer double quotes, trailing slash) into `WorkingDirectoryMetadata { host: Some("wsl.localhost"), path: "/<distro>[/...]" }`.
- [x] Malformed WSL UNC payloads (`\\127.0.0.1\c$`, `\\wsl.localhost\`, `\\wsl.localhost\..\evil`, `\\wsl.localhost\Ubuntu\..\etc`, `\\wsl.localhost\bad:distro\home`) are consume-ignored and never fall back to `OSC 9` notifications.
- [x] `harbor_pty::local_directory::is_local_host` (re-exported by `harbor-pty`) accepts `localhost` and OS-reported local computer names without DNS lookup and rejects remote hostnames.
- [x] `native_local_path(Some("wsl.localhost"), "/Ubuntu/home/alice")` and `local_directory(Some("wsl.localhost"), "/Ubuntu/home/alice")` return `None`.
- [x] Focused unit tests pass for `harbor-terminal` and `harbor-pty`.

## Out of Scope

- Local reparse-point validation or `inspect_local_directory` TOCTOU fixes (`#311`).
- `TERM_PROGRAM` / `TERM_PROGRAM_VERSION` injection (`#310`).
- Server-side split command resolution (`T0002`).
