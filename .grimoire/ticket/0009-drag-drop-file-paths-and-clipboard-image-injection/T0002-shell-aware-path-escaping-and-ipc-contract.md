# Shell-Aware Path Escaping and IPC v17 Contract

**Ticket ID:** T0002
**Source:** [Spec 0080](../../spec/0080-drag-drop-file-paths-and-clipboard-image-injection.md), [ADR 0137](../../adr/0137-drag-drop-file-paths-and-clipboard-image-injection.md), [ADR 0136](../../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md), [ADR 0124](../../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), GitHub Issue [#265](https://github.com/wangjq4214/harbor/issues/265)
**Status:** Done

## Goal

Bump `harbor-ipc` to `PROTOCOL_VERSION = 17` with remote-SSH leaf metadata, `ConfigUpdateDto.paste_image_path`, `ClientMessage::DropPaths`, and `ClientMessage::PasteImagePath`; implement server-authoritative shell-aware path translation/escaping and SSH refusal; and wire server workspace handlers with proper `Broadcast Input` isolation.

## Affected Surfaces

- `crates/harbor-ipc/src/lib.rs`, `crates/harbor-ipc/src/protocol.rs`, `crates/harbor-ipc/src/codec/tests.rs` — bump `PROTOCOL_VERSION` 16 → 17, add `paste_image_path: bool` to `ConfigUpdateDto`, add `is_remote_ssh: bool` (or equivalent remote-SSH launcher flag) to `PaneNodeDto::Leaf`, add `ClientMessage::DropPaths { pane_id, paths }` and `ClientMessage::PasteImagePath { session_id, path }`.
- `crates/harbor-app/src/tab_manager.rs` (and callers constructing `PaneNodeDto::Leaf` / `ConfigUpdateDto`) — propagate remote-SSH flag and `paste_image_path` across workspace tests and projections.
- `crates/harbor-server/src/workspace/path_escape.rs` (new) — shell-family detection (reusing `shell_inherit.rs` / `resume_executor.rs` conventions), path translation, quoting, SSH refusal, and control-character (`\0`, `\r`, `\n`) rejection.
- `crates/harbor-server/src/runtime.rs`, `crates/harbor-server/src/workspace/commands.rs`, `crates/harbor-server/src/workspace/tests.rs` — dispatch `DropPaths` and `PasteImagePath`, focus target pane on drop without broadcasting, broadcast `PasteImagePath` across local panes while refusing SSH with a non-blocking notice.

## Approach

- Classify target session shell from authoritative server launch provenance:
  - `pwsh` / `powershell`: PowerShell single-quote literal (`'...'`, doubling `'` → `''`, quoting when spaces, metacharacters, or quotes appear).
  - `cmd`: double-quote escaping (`"..."` when spaces or `cmd` metacharacters appear, handling trailing backslashes before closing quote).
  - `wsl.exe`: translate `C:\foo\bar` → `/mnt/c/foo/bar` and `\\wsl.localhost\<distro>\...` / `\\wsl$\<distro>\...` → `/...`, then POSIX single-quote (`'` → `'\''`).
  - Git Bash / MSYS (`bash`/`sh`/`zsh`, optional `.exe`): translate `C:\foo\bar` → `/c/foo/bar`, then POSIX single-quote.
  - `ssh` / `ssh.exe`: refuse both `DropPaths` and `PasteImagePath` with a non-blocking error notice (no PTY write, no upload).
- Reject any path containing `\0`, `\r`, or `\n` before formatting or writing to PTY.
- `DropPaths`: resolve the target pane in the server workspace, focus it if unfocused, format all paths joined with a single space, and write via `modes.paste(...)` **strictly to that pane** (bypassing `Broadcast Input`).
- `PasteImagePath`: respect `broadcast_target_sessions(session_id)` for local panes (aligned with `PasteText`), refusing SSH target panes with a non-blocking notice.

## Dependencies and Coordination

- **Blocked by:** `T0001` (`ConfigUpdateDto.paste_image_path` wires `ClipboardSettings.paste_image_path`).
- **Blocks:** `T0003` (`ClientMessage::DropPaths`) and `T0004` (`ConfigUpdateDto.paste_image_path`, `is_remote_ssh`, `ClientMessage::PasteImagePath`).
- **Coordination risks:** Updating `PROTOCOL_VERSION` and `PaneNodeDto::Leaf` touches test fixtures across `harbor-ipc`, `harbor-server`, `harbor-app`, `harbor-app-ui`, and `src/`.

## Acceptance

- [x] `PROTOCOL_VERSION == 17` and all IPC codec roundtrip tests pass for `ConfigUpdateDto.paste_image_path`, `PaneNodeDto::Leaf.is_remote_ssh`, `ClientMessage::DropPaths`, and `ClientMessage::PasteImagePath`.
- [x] Unit tests in `path_escape.rs` cover `pwsh`/`powershell`, `cmd` (including trailing backslashes & metacharacters), `wsl.exe` (drive paths & WSL UNC paths), Git Bash (`/c/...`), `ssh`/`ssh.exe` refusal, and `\0`/`\r`/`\n` rejection.
- [x] `DropPaths` focuses the targeted pane, inserts space-separated escaped paths via `modes.paste(...)`, and does not broadcast to sibling panes even when `broadcast_input == true`.
- [x] `PasteImagePath` respects `broadcast_input` across local panes and refuses SSH sessions with a non-blocking notice without writing to PTY.
- [x] `cargo test -p harbor-ipc -p harbor-server` passes.

## Out of Scope

- Client `winit` drag-and-drop wiring and highlight overlay (`T0003`).
- Client `arboard` image reading and temp file writing (`T0004`).
- Automatic file upload to remote SSH hosts.
