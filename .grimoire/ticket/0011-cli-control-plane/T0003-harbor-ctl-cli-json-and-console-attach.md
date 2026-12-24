# `harbor.exe ctl` CLI, `--json` Output, Windows Console Attach, and Isolation Tests

**Ticket ID:** T0003
**Source:** [Issue #263](https://github.com/wangjq4214/harbor/issues/263), [Spec 0082](../../spec/0082-cli-control-plane.md), [ADR 0139](../../adr/0139-cli-control-plane-over-harbor-ipc.md)
**Status:** Todo

## Goal

Implement the single-binary `harbor.exe ctl` CLI (`ls`, `new`, `split`, `send`, `capture`, `focus`, `--json`) with zero new external dependencies, best-effort Windows `AttachConsole(ATTACH_PARENT_PROCESS)` for headless CLI modes, `$HARBOR_PANE_ID` target fallback, fail-fast Named Pipe calls respecting full instance isolation, and focused CLI/IPC/pipe-isolation integration tests.

## Affected Surfaces

- `src/cli.rs` — parse `ctl <subcommand>` and allow `--instance`, `--pipe`, `--json`, and `-h`/`--help` before or after the subcommand; avoid `-h` alias for `--direction horizontal`.
- `src/ctl.rs` (new) — subcommand dispatch, target resolution (`--pane` → `$HARBOR_PANE_ID` → active pane; `focus` requires `--pane` or `--tab` or `$HARBOR_PANE_ID`), `--stdin` UTF-8 reading, named-key parsing (`enter`, `tab`, `esc`/`escape`, `backspace`, `up`/`down`/`left`/`right`, `home`, `end`, `pageup`/`pagedown`, `ctrl+<a-z>`), human-readable and `--json` rendering via `harbor-config::state_json`, and Windows best-effort `AttachConsole(ATTACH_PARENT_PROCESS)` when stdout/stderr are not redirected.
- `src/ipc_client.rs` — add fail-fast one-shot `send_control_request(endpoint, request, timeout)` that never auto-starts `harbor-server.exe`.
- `src/main.rs` — invoke best-effort console attachment for headless CLI modes (`ctl`, `--diagnostics`, `--quit-server`), run `ctl` with exit codes `0` (success), `1` (runtime/IPC/server error), and `2` (usage error), keeping stdout clean on errors.
- `tests/` — end-to-end CLI/IPC integration tests covering all subcommands, `--json` parsing, `HARBOR_PANE_ID` precedence, fail-fast exit code `1`, and Named Pipe isolation (`--instance`, `--pipe`, `harbor.portable`).

## Approach

- Reuse `resolve_pipe_name_with_overrides` from `harbor-ipc::endpoint` so `pipe > instance > portable > debug-dev > installed` precedence stays identical to GUI startup and `--quit-server` ([ADR 0131](../../adr/0131-dev-and-named-instance-server-isolation.md)).
- Keep zero new external dependencies (`clap` and `serde` are not added); reuse `harbor_config::state_json` string escaping/helpers to emit valid single-object JSON payloads.
- For `capture` without `--json`, write captured plain UTF-8 text directly to stdout without extra framing; with `--json`, emit one JSON object wrapping text, mode, and pane metadata.
- For `--lines` + `--last-command`, or `--pane` + `--tab` on `focus`, or `focus` with neither flag nor `$HARBOR_PANE_ID`, return exit code `2` with diagnostic message on stderr and empty stdout.
- Keep `windows_subsystem = "windows"` and existing MSI/ZIP packaging unchanged (no `harbor.com` shim or `harbor-ctl.exe`).

## Dependencies and Coordination

- **Blocked by:** `T0001` (`harbor-ipc` v19 control DTOs), `T0002` (live `harbor-server` control dispatcher for end-to-end verification).
- **Blocks:** `T0004` (bilingual docs and full workspace quality-gate verification).
- **Coordination risks:** Shared JSON field names must match Spec 0082 and `T0001`/`T0002` DTO definitions verbatim; test harnesses must clean up spawned isolated servers and set `HARBOR_SERVER_NO_TRAY=1`.

## Acceptance

- [ ] `harbor.exe ctl` supports `ls`, `new`, `split`, `send`, `capture`, and `focus` with `--instance`, `--pipe`, `--json`, and `-h`/`--help` accepted before or after the subcommand.
- [ ] Headless CLI modes (`ctl`, `--diagnostics`, `--quit-server`) perform best-effort `AttachConsole(ATTACH_PARENT_PROCESS)` only when stdout/stderr are not redirected handles; piped/redirected invocations capture stdout/stderr synchronously.
- [ ] Target resolution enforces `--pane` → `$HARBOR_PANE_ID` → active pane for `split`/`send`/`capture`, and mutually exclusive `--pane`/`--tab` (fallback `$HARBOR_PANE_ID`, else exit `2`) for `focus`.
- [ ] Every subcommand emits valid single-object JSON with `--json` on success, writes errors to stderr with empty stdout, and uses exit codes `0`/`1`/`2` consistently.
- [ ] All subcommands fail fast with exit code `1` when no server listens on the resolved pipe and never spawn `harbor-server.exe`.
- [ ] Integration tests verify subcommands, `--json` output, `HARBOR_PANE_ID` override behavior, and strict Named Pipe isolation across distinct `--instance` / `--pipe` / portable endpoints.

## Out of Scope

- Creating `harbor.com` or `harbor-ctl.exe` binaries or modifying `installer/windows/Harbor.wxs`.
- User documentation edits (`T0004`).
- `--ansi` SGR output or `Floating Scratchpad Terminal` addressing.
