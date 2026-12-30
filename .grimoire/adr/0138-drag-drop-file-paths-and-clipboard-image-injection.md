# Drag-and-Drop File Path Insertion and Clipboard Image Path Injection

**Status:** Active
**Date:** 2026-12-24
**Applies to:** `src/clipboard_image.rs`, `src/shell.rs`, `crates/harbor-server/src/workspace/path_escape.rs`, `crates/harbor-app-ui/src/workspace/`
**Enforced by:** `src/clipboard_image.rs`, `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-app-ui/tests/pane_input.rs`
**Revisit when:** Harbor adds automatic SSH file upload or exposes temp image quota/TTL settings in config.toml.
**Extends:** [ADR 0048](./0048-bounded-osc52-specific-clipboard-capacity.md), [ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md), [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0124](./0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0131](./0131-dev-and-named-instance-server-isolation.md), [ADR 0136](./0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md).
**Note (2026-12-30):** Client `handle_paste_command` and clipboard image paste tests moved into `src/remote_session/paste.rs`, and file-drop state/handlers moved into `src/remote_session/file_drop.rs`.

## Context

GitHub Issue [#265](https://github.com/wangjq4214/harbor/issues/265) streamlines passing local files and clipboard screenshots into shells and CLI-based AI coding agents, while explicitly excluding automatic upload to remote SSH hosts.

Repository inspection established several constraints shaping the design:

1. **Windows `winit 0.30` drop delivery:** `WindowEvent::HoveredFile`, `WindowEvent::HoveredFileCancelled`, and `WindowEvent::DroppedFile` are not currently wired in `src/shell.rs` or `crates/harbor-widget/src/winit.rs`. On Windows, `winit 0.30` emits one coordinate-less `WindowEvent::DroppedFile` per dropped file, so multi-pane targeting requires Win32 cursor hit-testing against active-tab `pane_rects` (already tracked by `PaneDragController` in `crates/harbor-app/src/pane_drag.rs`) and same-pump event coalescing.
2. **Clipboard paste flow:** `handle_paste_command` in `src/remote_session/commands.rs` currently calls only `arboard::Clipboard::get_text()` and returns `CommandCompletion::Unchanged` when no text is present. Workspace dependencies already include `arboard 3.6` and `image 0.25` (with `png`).
3. **Shell diversity on Windows:** `harbor-server` already distinguishes `wsl.exe` and POSIX Windows shells (`bash`/`sh`/`zsh`, optional `.exe`) in `crates/harbor-server/src/workspace/shell_inherit.rs`, and non-local launchers (`ssh`/`ssh.exe`, `wsl`/`wsl.exe`) in `crates/harbor-server/src/resume_executor.rs`. However, `harbor-ipc` (`PROTOCOL_VERSION = 16`) does not yet expose remote-SSH metadata to clients or separate drag-and-drop insertion from `ClientMessage::PasteText` (which broadcasts to all panes when `broadcast_input` is enabled).
4. **Temp image lifecycle & privacy:** Pasted screenshots must remain readable long enough for CLI agents to open them after injection, yet must stay bounded, isolated across installed/portable/dev/named instances ([ADR 0131](./0131-dev-and-named-instance-server-isolation.md)), restricted to the current user, and excluded from diagnostics bundles/logs.

## Decision

1. **Text-first clipboard image fallback gated by `[clipboard].paste_image_path`:**
   - Extend `[clipboard]` in `harbor-config` with `paste_image_path` (boolean, default `true`), validated strictly on hot reload alongside existing `[clipboard]` settings ([ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md)).
   - On normal `app.paste`, check `arboard::Clipboard::get_text()` first. Only when no text is available and `[clipboard].paste_image_path` is `true`, check `arboard::Clipboard::get_image()`.
   - When targeting an SSH session (`ssh`/`ssh.exe`), refuse clipboard image injection **before** writing a temp file and show a non-blocking `NotificationCard` notice.
   - Otherwise, encode the screenshot as lossless PNG into the bounded temp store and send `ClientMessage::PasteImagePath` so the server escapes/translates the path and writes it via bracketed-paste-aware terminal paste (`modes.paste(...)`), respecting `broadcast_input` across local panes just like `PasteText`.

2. **Server-authoritative shell-aware path translation and escaping (`harbor-ipc` v18):**
   - Bump `PROTOCOL_VERSION` from `17` to `18` to carry `paste_image_path` in `ConfigUpdateDto`, remote-SSH launcher metadata on `PaneNodeDto::Leaf` (enabling pre-write refusal on the client), `ClientMessage::DropPaths`, and `ClientMessage::PasteImagePath`.
   - Format and translate paths on `harbor-server` from authoritative session launch provenance (consistent with [ADR 0136](./0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md)):
     - **`pwsh` / `powershell`:** PowerShell single-quote literal (`'...'`, doubling `'` → `''`, quoting when spaces, metacharacters, or quotes are present).
     - **`cmd`:** Double-quote escaping (`"..."` when spaces or `cmd` metacharacters are present, safely handling trailing backslashes before the closing quote).
     - **`wsl.exe`:** Translate local Windows drive paths (`C:\foo\bar`) → `/mnt/c/foo/bar` and WSL UNC paths (`\\wsl.localhost\<distro>\...` / `\\wsl$\<distro>\...`) → `/...`, then POSIX single-quote (`'...'`, replacing `'` with `'\''`).
     - **Git Bash / MSYS (`bash`/`sh`/`zsh`, optional `.exe`):** Translate `C:\foo\bar` → `/c/foo/bar` (consistent with [ADR 0136](./0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md)), then POSIX single-quote.
     - **`ssh` / `ssh.exe`:** Refuse both clipboard image injection and local file drag-and-drop with a non-blocking `NotificationCard` notice (never uploading files automatically).
   - Defensively reject any path containing control characters (`\0`, `\r`, `\n`) so injected paths can never smuggle newline execution.

3. **Coordinate hit-tested pane drop targeting with `Broadcast Input` isolation:**
   - Handle `WindowEvent::HoveredFile`, `HoveredFileCancelled`, and `DroppedFile` in `src/shell.rs` and `src/remote_session/`.
   - Hit-test cursor position on Windows via `GetCursorPos` + `ScreenToClient` (converted to logical dp) against active-tab `pane_rects`.
   - Show a subtle drop-target highlight overlay over the hovered pane in `harbor-app-ui` (honoring `Application Appearance Mode` / `reduced_motion`; cleared on `HoveredFileCancelled`, `DroppedFile`, `Focused(false)`, or tab/topology change).
   - Coalesce same-pump `WindowEvent::DroppedFile` events (flushed in `about_to_wait` / before non-drop events) into a single `ClientMessage::DropPaths` message inserting space-separated escaped paths as one paste sequence.
   - Dropping onto a pane focuses that pane if unfocused and inserts strictly into that targeted pane — isolated from `Broadcast Input`, consistent with pointer-event isolation in [ADR 0124](./0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md).
   - Ignore drops when any modal overlay is open (`Confirmation Input Gate`, `Command Palette`, `Quick Save`, `Resume Overlay`) or when the cursor lies outside any active pane (such as over `tab_rail` or window chrome).

4. **Bounded, isolated, current-user-DACL temp image store with fixed internal bounds:**
   - Directory placement: `%TEMP%\harbor\clipboard-images` in Installed mode, `<portable_dir>\tmp\clipboard-images` in Portable Distribution Mode, isolated under `instances/<instance_key>/clipboard-images` for dev/named instances ([ADR 0131](./0131-dev-and-named-instance-server-isolation.md)), created with a current-user Windows DACL.
   - Only `[clipboard].paste_image_path` is exposed in `config.toml`; quotas, TTL, and directory path stay fixed internally:
     - Raw RGBA decode sanity cap: `128 MiB`.
     - Encoded PNG per-image cap: `32 MiB`.
     - Directory quota: max `50` files and max `128 MiB` total size (oldest-first FIFO eviction before writing).
     - TTL auto-cleanup: delete files older than `24 hours` on startup and before each write. Do **not** wipe the directory on clean server shutdown, so CLI agents reading recently pasted screenshots remain unaffected.
   - Filenames use timestamp + random suffix (`harbor-clip-<ts>-<rand>.png`); clipboard contents and user file paths are never written to diagnostic bundles or logs.

## Alternatives Rejected

- **Client-only fixed PowerShell/Windows quoting:** Rejected because `harbor-server` owns authoritative session launch provenance and Windows users routinely mix `pwsh`, `cmd`, `wsl.exe`, Git Bash, and `ssh.exe` panes in the same window.
- **Gating clipboard image paste behind a dedicated command or `?2004` only:** Rejected because users expect standard `Ctrl+V` / `app.paste` to paste screenshots seamlessly into shells and CLI coding agents without requiring a separate shortcut or manual bracketed-paste detection.
- **Always dropping files onto the currently focused pane without hit-testing:** Rejected because dragging onto a visible pane in a split layout should target the pane under the cursor and isolate pointer-driven drops from `Broadcast Input`.
- **Exposing quota, TTL, or temp directory overrides in `config.toml`:** Rejected to keep configuration surface minimal; fixed safe internal defaults avoid footguns while meeting Issue [#265](https://github.com/wangjq4214/harbor/issues/265).
- **Wiping the temp image directory on clean server shutdown:** Rejected because agents or background commands may still read recently pasted screenshot paths after a restart or detach/shutdown cycle.

## Consequences

- Dragging one or more local files onto a terminal pane inserts shell-appropriate escaped paths directly into the targeted pane with clear hover feedback and safe `Broadcast Input` isolation.
- Pasting a screenshot via `app.paste` works seamlessly on local `pwsh`/`cmd`/WSL/Git Bash panes while staying disabled cleanly on SSH sessions or when `[clipboard].paste_image_path = false`.
- `PROTOCOL_VERSION` increments to `18`, requiring matching `harbor` client and `harbor-server` builds.
- Temporary screenshot disk usage stays bounded without manual cleanup or privacy leakage into diagnostics.
