# CLI Control Plane over harbor-ipc

**Status:** Active
**Date:** 2026-12-24
**Applies to:** `src/cli.rs`, `src/ctl.rs`, `crates/harbor-ipc/src/protocol/control.rs`, `crates/harbor-server/src/workspace/control.rs`
**Enforced by:** `tests/ctl_e2e.rs`, `crates/harbor-server/src/workspace/tests.rs`
**Revisit when:** harbor ctl ships a dedicated console binary, auto-starts harbor-server, or exposes scratchpad/ANSI capture.
**Extends:** [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0124](./0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0127](./0127-agent-progress-status-notifications-and-attention-navigation.md), [ADR 0131](./0131-dev-and-named-instance-server-isolation.md), [ADR 0137](./0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)

## Context

`harbor-server` already owns terminal sessions, PTY lifetimes, tabs, vertical tab groups, pane split trees, CWD tracking (`OSC 9;9` / `OSC 7`), command/progress/status markers (`OSC 133`, `OSC 9;4`, `OSC 7501`), and attention flags behind the local Windows Named Pipe (`harbor-ipc`, [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)). However, external scripts, editor integrations, and AI coding agents have no scriptable CLI control plane to inspect topology, create or split tabs/panes, inject targeted input, capture plain text or the latest command output, or switch focus.

Introducing `harbor ctl` (#263) must resolve five durable design tensions without regressing packaging, IPC security, or GUI state ownership:

1. **GUI-subsystem entry point vs. CLI console output:** Release builds of `harbor.exe` use `windows_subsystem = "windows"`. Shipping extra binaries (`harbor.com` or `harbor-ctl.exe`) changes installer/ZIP layouts, whereas keeping a single executable needs predictable stdout/stderr behavior for both redirected automation callers and interactive shells.
2. **One-shot automation vs. single attached GUI client:** `harbor-ipc` allows at most one attached GUI frontend per server instance (`ConnectMode::Attach`). CLI commands must execute cleanly alongside an attached GUI window without displacing or detaching it, and without exposing any unauthenticated network listener.
3. **Target addressing and `Floating Scratchpad Terminal` scope:** Child shells inside Harbor currently receive `TERM_PROGRAM=Harbor` and `TERM_PROGRAM_VERSION`, but no stable pane identifier. Commands invoked from inside a pane (for example by an agent or script) need deterministic default addressing separate from regular vs. scratchpad lifecycle complexity.
4. **Input safety vs. programmatic automation:** `Broadcast Input` ([ADR 0124](./0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)) mirrors interactive GUI keyboard/paste input across all panes in a tab, and GUI multiline paste requires an in-window confirmation overlay. Programmatic `ctl send` must not accidentally spray automation input across sibling panes or stall on a GUI dialog.
5. **Non-mutating capture vs. GUI selection helpers:** `Terminal::select_and_extract_command_output` mutates visual selection in the viewport, which is inappropriate for a read-only CLI inspection command.

## Decision

- **Single `harbor.exe ctl` entry point with best-effort parent console attachment:**
  - Keep `harbor.exe` as the single CLI entry point (`harbor.exe ctl <subcommand>`) without introducing a `harbor.com` console shim or separate `harbor-ctl.exe` binary, keeping MSI/ZIP packaging unchanged.
  - For headless CLI modes (`ctl`, `--diagnostics`, `--quit-server`), call `AttachConsole(ATTACH_PARENT_PROCESS)` on a best-effort basis when stdout/stderr are not already redirected handles. Piped/captured scripts, editors, and AI coding agents receive stdout/stderr natively; interactive shells remain subject to Windows GUI-subsystem non-blocking launch semantics unless stdout/stderr are redirected.
- **Non-displacing one-shot `ConnectMode::Control` over `harbor-ipc` (v19):**
  - Bump `harbor_ipc::PROTOCOL_VERSION` from `18` to `19` and add `ConnectMode::Control` as a one-shot request-response exchange over the existing local Windows Named Pipe (`PIPE_REJECT_REMOTE_CLIENTS`; no TCP listener).
  - Reuse `resolve_pipe_name_with_overrides` (`pipe > instance > portable > debug-dev > installed` per [ADR 0131](./0131-dev-and-named-instance-server-isolation.md)), honoring `--pipe` / `HARBOR_IPC_PIPE` and `--instance` / `HARBOR_INSTANCE`.
  - `ConnectMode::Control` never displaces or detaches an attached GUI client. State-mutating control requests push the corresponding `WorkspaceTopologyChanged`, `TerminalUpdate`, `HostEffectDto::SetWindowTitle`, or `FocusWindow` messages to any attached GUI client.
  - Keep zero new external dependencies: hand-rolled CLI parsing, existing `harbor-ipc` binary `Encode`/`Decode`, and JSON serialization built on `harbor-config::state_json` helpers (no `clap` or `serde`).
- **Fail-fast when `harbor-server` is unavailable and non-spawning `focus`:**
  - Every `harbor ctl` subcommand fails fast with exit code `1` when no `harbor-server` is listening on the resolved pipe; `ctl` never auto-starts `harbor-server.exe`.
  - `ctl focus` updates authoritative server tab/pane focus (expanding collapsed parent `Tab Group`s, unmaximizing when targeting a different pane in a maximized tab, and clearing `unread` / `needs_attention` per `ServerWorkspace::focus_session`) and sends `FocusWindow` only if a GUI client is already attached. It never auto-spawns `harbor.exe` when headless.
- **`HARBOR_PANE_ID` injection, target precedence, and v1 Scratchpad exclusion:**
  - Inject `HARBOR_PANE_ID=<pane_id>` into spawned child PTY environments so scripts and agents running inside a Harbor pane can address their own pane deterministically.
  - Resolve pane targets in strict order: explicit `--pane <id>` → `$HARBOR_PANE_ID` → server's currently active/focused pane (`split`, `send`, `capture`). For `focus`, accept mutually exclusive `--pane <id>` or `--tab <id>`, falling back to `$HARBOR_PANE_ID` when neither is supplied (otherwise exit `2`).
  - Exclude `Floating Scratchpad Terminal` ([ADR 0137](./0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)) from `ctl` v1; `ls`, `new`, `split`, `send`, `capture`, and `focus` operate exclusively on regular workspace tabs, groups, and panes.
- **Surgical single-pane `send` and strictly read-only plain-text `capture`:**
  - `ctl send` delivers text or named keys strictly to the resolved single pane, ignoring `ServerTab.broadcast_input` even when broadcast mode is active and bypassing GUI multiline-paste confirmation (gated by same-user local Named Pipe isolation).
  - `ctl capture` emits plain UTF-8 text only in v1 (no `--ansi` SGR output) and uses read-only extraction APIs that never mutate visual selection or viewport `view_offset`. It supports visible viewport (default), `--lines <N>` (tail including primary scrollback, capped at available rows; visible viewport only on alternate screen), and `--last-command` (latest retained `OSC 133` command output, failing with exit `1` when unavailable or on alternate screen).
- **Tab metadata inspection and mutation (`ctl ls` / `ctl tab`, sharing IPC v34):**
  - `ControlTabDto` exposes `custom_title`, `color_tag`, and `pinned` in both human-readable and `--json` `ctl ls` outputs.
  - `ctl tab` (`ControlRequest::Tab` / `ControlResponse::Tab`) updates `custom_title` / `--clear-title`, `color_tag` / `--clear-color`, and `--pin` / `--unpin` on a single regular tab, resolving target precedence as `--tab <id>` / `--pane <id>` → `$HARBOR_PANE_ID` → active tab, reusing server-side title normalization, container-scoped pin-to-top ordering, and `workspace-state.json` dirty tracking, and broadcasting `WorkspaceTopologyChanged` to attached GUI clients.
  - Missing mutation flags, invalid color names, and conflicting flag pairs (`--tab` + `--pane`, `--title` + `--clear-title`, `--color` + `--clear-color`, `--pin` + `--unpin`) exit with code `2`. Color updates on grouped tabs are rejected server-side (exit code `1`) before mutating any field to preserve single `TabGroup` color ownership.

## Alternatives Rejected

- **Shipping a `harbor.com` console shim or separate `harbor-ctl.exe` binary:** Rejected for v1 to avoid altering MSI/ZIP packaging, Start Menu/PATH conventions, and dual-binary deployment (`harbor.com` would provide synchronous interactive output, whereas a separate `harbor-ctl.exe` also diverges from the requested `harbor ctl` command surface).
- **Auto-starting `harbor-server.exe` on `ctl` calls:** Rejected because headless inspection/automation probes must not unexpectedly spawn resident background daemons or open windows (`focus`).
- **Unauthenticated remote TCP listener:** Explicitly ruled out by Issue #263; local same-user Windows Named Pipes (`PIPE_REJECT_REMOTE_CLIENTS`) remain the sole IPC transport.
- **Honoring `Broadcast Input` during `ctl send`:** Rejected because programmatic pane targeting must be surgical and deterministic; broadcasting an agent/script command into sibling panes creates severe accidental-input risk.
- **Supporting `--ansi` SGR capture or `Floating Scratchpad Terminal` in v1:** Deferred to keep `harbor-ipc` v19 and initial CLI scope minimal and well-bounded.

## Consequences

- Scripts, editor integrations, and AI coding agents gain full local control over regular Harbor tabs, groups, and panes via `harbor ctl` with `--json` output and full instance isolation across Installed, Portable, Dev, and Named-Instance servers.
- Existing `harbor.exe` / `harbor-server.exe` packaging remains unchanged with zero new workspace dependencies.
- Attached GUI windows stay connected and reflect mutations made via `harbor ctl` in real time.
- Interactive shell callers running release `harbor.exe ctl ...` without stdout/stderr redirection must account for Windows GUI-subsystem non-blocking return semantics; redirected/piped invocations and automation runners capture output and exit codes synchronously.
- `harbor-terminal` must expose a read-only command-output and tail-lines extraction path so `ctl capture` never disturbs user selection or scroll position.
- Support for a `harbor.com` console shim, `--ansi` SGR capture, `Floating Scratchpad Terminal` addressing, and streaming event subscriptions remain clean future extensions.
