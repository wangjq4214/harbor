# CLI Control Plane (`harbor ctl`)

**Spec ID:** 0082
**Status:** Draft
**Date:** 2026-12-24
**Sources:** [Issue #263](https://github.com/wangjq4214/harbor/issues/263), conversation refinement decisions (2026-12-24), [CONTEXT.md](../CONTEXT.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md), [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md), [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md), [ADR 0139](../adr/0139-cli-control-plane-over-harbor-ipc.md)

## Requirements

1. **Single CLI entry point and Windows console handling:**
   - Expose all control-plane commands under the existing single executable: `harbor.exe ctl <subcommand>`. Do not introduce a `harbor.com` shim or a separate `harbor-ctl.exe` binary; MSI/ZIP packaging remains unchanged.
   - For headless CLI modes (`ctl`, `--diagnostics`, `--quit-server`), call `AttachConsole(ATTACH_PARENT_PROCESS)` on a best-effort basis when stdout/stderr are not already redirected handles. Piped/captured scripts, editors, and AI coding agents receive stdout/stderr natively.
   - Keep zero new third-party dependencies: hand-rolled CLI parsing in `src/cli.rs` (plus `src/ctl.rs`), existing `harbor-ipc` binary `Encode`/`Decode`, and JSON serialization built on `harbor-config::state_json` helpers (no `clap` or `serde`).
   - Accept `--instance <name>`, `--pipe <name>`, and `--json` before or after the `ctl` subcommand.
   - Standard exit codes: `0` on success, `1` on IPC/server/runtime error, `2` on CLI usage/argument error. On error, emit diagnostics to stderr and keep stdout empty.

2. **Local IPC transport, isolation, and GUI non-displacement:**
   - Add a non-displacing, one-shot request-response `ConnectMode::Control` exchange over the existing local Windows Named Pipe (`PIPE_REJECT_REMOTE_CLIENTS`; no TCP listener), bumping `harbor_ipc::PROTOCOL_VERSION` from `18` to `19`.
   - Reuse `resolve_pipe_name_with_overrides` honoring strict precedence `pipe > instance > portable > debug-dev > installed` ([ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md)), including `--pipe` / `HARBOR_IPC_PIPE` and `--instance` / `HARBOR_INSTANCE`.
   - Executing any `harbor ctl` command MUST NOT displace, detach, or disrupt an already-attached GUI client. State-mutating commands push corresponding `WorkspaceTopologyChanged`, `TerminalUpdate`, `HostEffectDto::SetWindowTitle`, or `FocusWindow` messages to any attached GUI client.
   - All `ctl` subcommands fail fast with exit code `1` when no `harbor-server` is listening on the resolved pipe; `ctl` never auto-starts `harbor-server.exe`.

3. **Pane addressing, `HARBOR_PANE_ID`, and v1 Scratchpad exclusion:**
   - Inject `HARBOR_PANE_ID=<pane_id>` into spawned child PTY environments alongside existing `TERM_PROGRAM=Harbor` / `TERM_PROGRAM_VERSION` defaults (existing `HARBOR_INSTANCE` / `HARBOR_IPC_PIPE` inheritance continues unchanged).
   - For pane-targeted subcommands (`split`, `send`, `capture`), resolve target pane in strict precedence: explicit `--pane <id>` → `$HARBOR_PANE_ID` environment variable → server's currently active/focused pane.
   - For `focus`, accept mutually exclusive `--pane <id>` or `--tab <id>`; if neither is passed, fall back to `$HARBOR_PANE_ID`, otherwise exit `2` (usage error).
   - Exclude `Floating Scratchpad Terminal` ([ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)) from `ctl` v1: all subcommands operate exclusively on regular workspace tabs, groups, and panes.

4. **Subcommand contracts:**
   - **`ls`:** List regular workspace topology and status:
     - Groups: `id`, `name`, `default_directory`, `collapsed`, `persistent`.
     - `rail_order` and `active_tab`.
     - Tabs: `id`, `group_id`, `title`, `active`, `focused_pane`, `maximized_pane`, `broadcast_input`, `unread`, `needs_attention`.
     - Panes in pre-order: `pane_id`, `session_id`, `tab_id`, `focused`, `active`, `title`, `profile_id`, `cwd`, `rows`, `cols`, `is_alt_screen`, `unread`, `needs_attention`, `command_status`, `progress`, `program_status`.
   - **`new`:** Create a regular workspace tab with optional `--group <id>`, `--profile <id>`, and `--dir <path>` (validated absolute existing directory, matching existing profile/group launch rules per [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)). Returns `tab_id`, `pane_id`, `session_id`.
   - **`split`:** Split the resolved target pane along `--direction horizontal|vertical` (default `horizontal`; do not define `-h` as a direction alias so `-h`/`--help` remains help), with optional `--pane <id>`, `--profile <id>`, and `--dir <path>`. Returns `tab_id`, `pane_id`, `session_id`.
   - **`send`:** Deliver input strictly to the single resolved target pane:
     - MUST ignore `ServerTab.broadcast_input` even when broadcast mode is active on the target tab ([ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)).
     - MUST bypass GUI multiline-paste confirmation (protected by same-user local Named Pipe isolation).
     - Support positional text, `--stdin` (UTF-8 text from stdin), `--enter` (append `\r` after payload), `--no-paste` (send raw bytes instead of bracketed paste framing when bracketed paste mode is enabled), and `--key <name>` for common named keys (`enter`, `tab`, `esc`/`escape`, `backspace`, `up`, `down`, `left`, `right`, `home`, `end`, `pageup`, `pagedown`, `ctrl+<a-z>`).
   - **`capture`:** Capture plain UTF-8 text from the resolved target pane without mutating state:
     - Strictly read-only: MUST NOT alter visual selection or viewport `view_offset` (must not reuse mutating `Terminal::select_and_extract_command_output`).
     - Default mode: visible viewport text.
     - `--lines <N>`: last `N` lines including retained primary scrollback tail (bounded to available rows; visible viewport only on alternate screen).
     - `--last-command`: read-only extraction of latest retained `OSC 133` command output; fails with exit code `1` if no `OSC 133` command output is tracked or the pane is in alternate screen.
     - `--lines` and `--last-command` are mutually exclusive (exit code `2`).
     - Plain text only in v1 (no `--ansi` SGR output).
   - **`focus`:** Update authoritative server tab/pane focus for `--pane <id>` or `--tab <id>`:
     - Expand a collapsed parent `Tab Group` when targeting a tab/pane inside it, unmaximize if targeting a different pane in a maximized tab, and clear `unread` and `needs_attention` via `ServerWorkspace::focus_session` ([ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md)).
     - Send `FocusWindow` only when a GUI client is already attached; never auto-spawn `harbor.exe` when headless.

5. **Output format and `--json`:**
   - Human-readable tabular/plain output by default (for `capture`, raw captured text directly to stdout without extra framing).
   - With `--json`, emit exactly one valid JSON object to stdout on success across all six subcommands (e.g., `capture --json` wraps the text alongside pane metadata and mode). On error, exit non-zero with diagnostics on stderr and nothing on stdout.

6. **Bilingual documentation:**
   - Document `harbor ctl` subcommands, flags, `HARBOR_PANE_ID`, `--json`, exit codes, instance isolation, and Windows GUI-subsystem interactive caveat in both `docs/app/` and `docs/zh-CN/app/` per [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md).

## Solution

- **Wire protocol (`crates/harbor-ipc`):**
  - Bump `PROTOCOL_VERSION` from `18` to `19` and add `ConnectMode::Control`.
  - Add typed request/response/error DTOs (`ControlRequest`, `ControlResponse`, `ControlError`, `ControlLsPayload`, `ControlGroupDto`, `ControlTabDto`, `ControlPaneDto`, `ControlSpawnResult`, `ControlCaptureMode`, `ControlCapturePayload`, `ControlKey`, `ControlSendTarget`, `ControlFocusTarget`, etc.) deriving `Encode` / `Decode`.
- **Child environment and non-mutating capture (`crates/harbor-pty`, `crates/harbor-terminal`, `crates/harbor-server`):**
  - Pass `HARBOR_PANE_ID=<pane_id>` into spawned child PTY environments in `crates/harbor-server` / `crates/harbor-pty` (ensuring `new`, `split`, initial default tab, and restored tabs all receive their actual assigned `pane_id`).
  - Add read-only plain-text extraction methods on `harbor-terminal` (`Screen` / `Terminal`) for visible viewport text, tail `N` lines including primary scrollback, and latest retained `OSC 133` command output without modifying selection state or `view_offset`.
- **Server control dispatcher (`crates/harbor-server`):**
  - Extend `ServerRuntime` accept/control handling to accept `ConnectMode::Control`, read one `ControlRequest`, dispatch it on the authoritative `ServerState` loop without touching `self.attached`, write one `ControlResponse`, and close the control stream.
  - On mutating commands (`new`, `split`, `send` when updating terminal output, `focus`), reuse existing broadcast helpers to push `WorkspaceTopologyChanged`, `TerminalUpdate`, `HostEffectDto::SetWindowTitle`, and (for `focus` only when attached) `FocusWindow` to the attached GUI client.
  - Route `send` directly to the single target `session_id` (bypassing `broadcast_target_sessions` and paste confirmation) and validate that target pane/tab IDs belong to regular workspace tabs (excluding scratchpad).
- **CLI client (`src/`):**
  - Extend `src/cli.rs` with `CliAction::Ctl { endpoint, json, command }` supporting global flags (`--instance`, `--pipe`, `--json`, `-h`/`--help`) before or after the subcommand.
  - Add `src/ctl.rs` implementing subcommand argument parsing, `$HARBOR_PANE_ID` fallback, stdin reading for `--stdin`, key-name parsing, human/JSON formatting (via `harbor-config::state_json` escaping/helpers), and Windows best-effort `AttachConsole(ATTACH_PARENT_PROCESS)` helper invoked for headless CLI actions in `src/main.rs`.
  - Add a fail-fast one-shot `send_control_request(endpoint, request, timeout)` helper in `src/ipc_client.rs`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| CLI & console seam | `src/main.rs`, `src/cli.rs`, `src/ctl.rs` | Args, optional `$HARBOR_PANE_ID`, optional stdin, optional `--instance`/`--pipe`/`--json` | Parsed `ControlRequest`, exit code (`0`/`1`/`2`), stdout payload (clean on error), stderr diagnostics, best-effort `AttachConsole` |
| Control wire seam | `src/ipc_client.rs` ↔ `harbor-ipc` v19 ↔ `harbor-server/src/runtime.rs` | `ConnectMode::Control` handshake, one `ControlRequest` frame over local Named Pipe | One `ControlResponse` frame without displacing attached GUI; fail-fast `ServerUnavailable` when no server listens |
| Server workspace seam | `runtime.rs` ↔ `ServerWorkspace` | Validated regular tab/group/pane IDs, surgical `send`, read-only `capture`, `focus` | Authoritative state mutation + live GUI sync messages (`WorkspaceTopologyChanged`, `TerminalUpdate`, `SetWindowTitle`, `FocusWindow`) |
| Terminal & PTY seam | `ServerWorkspace` ↔ `harbor-pty` / `harbor-terminal` | Assigned `pane_id` at spawn; capture mode (`Visible`, `Lines(N)`, `LastCommand`) | `HARBOR_PANE_ID` in child PTY env; read-only UTF-8 text extraction with zero mutation to selection or `view_offset` |

## End-to-End Tests

### List workspace topology as human text and `--json`
- **Given:** A running `harbor-server` with a tab group, multiple regular tabs, a split tab, an active pane with known `OSC 9;9` / `OSC 7` CWD and status markers, and an optional open `Floating Scratchpad Terminal`.
- **When:** Running `harbor ctl ls` and `harbor ctl ls --json`.
- **Then:** Exit code is `0`; both outputs list regular groups, `rail_order`, `active_tab`, tabs, and panes in pre-order with metadata/status fields; `--json` emits one valid JSON object; the scratchpad session is excluded.

### Create and split tabs/panes with attached GUI synchronization
- **Given:** A running `harbor-server` with an attached GUI client and a valid directory path and profile.
- **When:** Running `harbor ctl new --group <id> --profile <id> --dir <path> --json` and `harbor ctl split --pane <id> --direction vertical --dir <path> --json`.
- **Then:** Exit code is `0`; JSON outputs contain the newly created `tab_id`, `pane_id`, and `session_id`; the attached GUI remains connected and receives `WorkspaceTopologyChanged` (and title updates) reflecting the new tab and split pane.

### Surgical single-pane `send` ignores `Broadcast Input` and paste confirmation
- **Given:** A multi-pane tab with `Broadcast Input` enabled (`broadcast_input = true`) and a target pane running in bracketed-paste mode.
- **When:** Running `harbor ctl send --pane <target> --enter "line1\nline2"` and `harbor ctl send --pane <target> --key ctrl+c` (plus `--stdin` and `--no-paste` variants).
- **Then:** Only `<target>` receives the multiline payload/keys; sibling panes receive nothing; no GUI confirmation overlay blocks execution; exit code is `0`.

### Read-only `capture` modes preserve selection and viewport scroll
- **Given:** A target pane with primary scrollback history, a tracked `OSC 133` command output, an active user visual selection, and a scrolled-up `view_offset > 0` (plus a second pane in alternate screen).
- **When:** Running `harbor ctl capture`, `harbor ctl capture --lines 50`, and `harbor ctl capture --last-command` (both plain and `--json`), and running `--last-command` on the alternate-screen pane.
- **Then:** Returned plain UTF-8 text matches expected viewport, tail lines, or latest `OSC 133` output; user visual selection and `view_offset` remain completely unchanged; `--last-command` on alternate screen or without tracked output exits `1` with stderr error and empty stdout; combining `--lines` and `--last-command` exits `2`.

### `focus` updates server focus, expands collapsed group, and handles headless vs. attached GUI
- **Given:** A tab inside a collapsed `Tab Group` with `unread`/`needs_attention` set.
- **When:** Running `harbor ctl focus --pane <id>` once with a GUI attached and once with no GUI attached.
- **Then:** Server activates the target tab/pane, expands the collapsed group, unmaximizes if another pane was maximized, and clears `unread`/`needs_attention`; attached GUI receives `WorkspaceTopologyChanged` + `FocusWindow`; headless server does NOT auto-spawn `harbor.exe`. Passing both `--pane` and `--tab`, or neither without `$HARBOR_PANE_ID`, exits `2`.

### `HARBOR_PANE_ID` default addressing and explicit override
- **Given:** A shell/agent spawned inside a Harbor pane with `HARBOR_PANE_ID` set to pane `A`, while pane `B` is currently focused in the server.
- **When:** Running `harbor ctl capture` / `harbor ctl send` without `--pane`, and then with `--pane B`.
- **Then:** Unflagged invocation targets pane `A` (`$HARBOR_PANE_ID`); explicit `--pane B` overrides the environment variable and targets pane `B`.

### Named Pipe isolation across Installed, Portable, Dev, and Named instances
- **Given:** Two concurrently running isolated `harbor-server` instances (e.g., `--instance a` vs. `--instance b`, or `--pipe` / portable directory).
- **When:** Running `harbor ctl ls --json --instance a` vs. `harbor ctl ls --json --instance b` (and `HARBOR_INSTANCE` / `HARBOR_IPC_PIPE`).
- **Then:** Each command talks strictly to its matching server instance with zero cross-talk.

### Fail-fast when no server is listening
- **Given:** An isolated pipe/instance name with no running `harbor-server`.
- **When:** Running any `harbor ctl` subcommand (e.g., `ls`, `new`, `focus`).
- **Then:** Command exits quickly with code `1`, prints an error to stderr with empty stdout, and does not spawn `harbor-server.exe`.

## Decisions

- **Choice:** Keep single `harbor.exe ctl` binary with best-effort `AttachConsole(ATTACH_PARENT_PROCESS)` for headless CLI modes (`ctl`, `--diagnostics`, `--quit-server`).
  - **Reason/source:** Confirmed in conversation refinement (2026-12-24); keeps MSI/ZIP packaging unchanged while supporting redirected/piped scripting and agents cleanly ([ADR 0139](../adr/0139-cli-control-plane-over-harbor-ipc.md)).
- **Choice:** Add one-shot non-displacing `ConnectMode::Control` on `harbor-ipc` v19 over local Named Pipes only; fail fast when no server listens; `focus` never spawns `harbor.exe`.
  - **Reason/source:** Confirmed in conversation refinement (2026-12-24); aligns with [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md), and Issue #263 non-goal excluding TCP listeners ([ADR 0139](../adr/0139-cli-control-plane-over-harbor-ipc.md)).
- **Choice:** Inject `HARBOR_PANE_ID` into child PTYs with resolution `--pane` → `$HARBOR_PANE_ID` → active pane; exclude `Floating Scratchpad Terminal` from v1.
  - **Reason/source:** Confirmed in conversation refinement (2026-12-24); enables deterministic in-pane agent scripting while keeping v1 focused on regular tabs/groups/panes ([ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md), [ADR 0139](../adr/0139-cli-control-plane-over-harbor-ipc.md)).
- **Choice:** Make `send` strictly single-pane (ignoring `Broadcast Input` and bypassing paste confirmation) and `capture` strictly read-only plain text (visible / `--lines <N>` / `--last-command`).
  - **Reason/source:** Confirmed in conversation refinement (2026-12-24); prevents accidental cross-pane injection and avoids mutating selection/scrollback during inspection ([ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0139](../adr/0139-cli-control-plane-over-harbor-ipc.md)).
- **Choice:** Zero new external dependencies (`clap`/`serde` not added); reuse `harbor-config::state_json` for `--json`, `0`/`1`/`2` exit codes, and bilingual docs in `docs/app/` + `docs/zh-CN/app/`.
  - **Reason/source:** Reversible defaults consistent with existing repository patterns (`src/cli.rs`, `crates/harbor-ipc`, `crates/harbor-server/src/group_state.rs`, [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)).

## Test Plan

- **Unit & protocol tests (`crates/harbor-ipc`, `crates/harbor-pty`, `crates/harbor-terminal`):**
  - `PROTOCOL_VERSION == 19` and round-trip encode/decode tests for `ConnectMode::Control` and all request/response/error DTOs.
  - Child environment test asserting `HARBOR_PANE_ID` is injected with the assigned pane ID.
  - Read-only capture tests verifying visible viewport, `--lines <N>` (including scrollback and alt-screen clamping), and `--last-command` (OSC 133 extraction, empty/missing/alt-screen errors) leave `SelectionBounds` and `view_offset` untouched.
- **Server integration tests (`crates/harbor-server`):**
  - In-process server tests executing all 6 control commands both headless and alongside an attached mock GUI pipe stream (verifying GUI non-displacement and pushed `WorkspaceTopologyChanged` / `TerminalUpdate` / `FocusWindow` messages).
  - Verify surgical `send` with `broadcast_input = true`, v1 scratchpad exclusion, `new`/`split` directory validation, and `focus` collapsed-group expansion/unmaximize/attention clear.
- **CLI & pipe-isolation tests (`src/cli.rs`, `src/ctl.rs`, `tests/`):**
  - Flag parsing (global flags before/after subcommand, `-h`/`--help`, mutually exclusive flags, exit code `2` cases), key-name parsing, `--pane` → `$HARBOR_PANE_ID` → active precedence, valid JSON output and clean stdout on errors, fail-fast exit code `1` when server absent, and isolation across `--instance` / `--pipe` / portable endpoints.
- **Repository quality gates:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (runs `cargo fmt --all -- --check`, `python scripts/docs/check_docs.py`, `python scripts/ci/check_layout.py`, and version/fixture checks — note that Issue #263 cites `python scripts/check_docs.py`, while the actual script path in this repository is `scripts/docs/check_docs.py`).

## Out of Scope

- Unauthenticated remote TCP listeners or network IPC (local Windows Named Pipe only, per Issue #263).
- `Floating Scratchpad Terminal` targeting/management in `harbor ctl` v1 ([ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)).
- `--ansi` SGR-styled output from `capture` in v1.
- Separate `harbor.com` console shim or `harbor-ctl.exe` binary.
- Auto-starting `harbor-server.exe` on `ctl` calls or auto-spawning `harbor.exe` on `ctl focus`.
- Streaming/watch event subscriptions (e.g., `ctl events`) or destructive close/group-mutation subcommands beyond the six requested (`ls`, `new`, `split`, `send`, `capture`, `focus`).

## Future Evolution

- Add a lightweight `harbor.com` console shim if users require synchronous stdout/stderr directly in interactive PowerShell/cmd without redirection.
- Add `capture --ansi` if downstream automation needs SGR styling alongside plain text.
- Extend `ctl` addressing to inspect/control the `Floating Scratchpad Terminal` once v1 regular-workspace automation stabilizes.
- Consider optional streaming/event subscriptions over `ConnectMode::Control` if polling `ls`/`capture` proves insufficient for editor or agent integrations.
