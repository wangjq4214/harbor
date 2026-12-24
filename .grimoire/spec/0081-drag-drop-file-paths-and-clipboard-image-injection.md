# Drag-and-Drop File Path Insertion and Clipboard Image Path Injection

**Spec ID:** 0081
**Status:** Testing
**Date:** 2026-12-24
**Sources:** GitHub Issue [#265](https://github.com/wangjq4214/harbor/issues/265), [ADR 0138](../adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md), [ADR 0048](../adr/0048-bounded-osc52-specific-clipboard-capacity.md), [ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md), [ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md), [ADR 0136](../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md); affected surfaces: `crates/harbor-config/src/{lib,parse,paths}.rs`, `crates/harbor-ipc/src/{lib,protocol}.rs`, `crates/harbor-server/src/{runtime,workspace/}.rs`, `crates/harbor-app/src/`, `crates/harbor-app-ui/src/`, `src/{shell,remote_session}.rs`, `src/remote_session/commands.rs`, `docs/app/{configuration,commands,panes}.md`, `docs/terminal/security.md`, and `docs/zh-CN/` mirrors.

## Requirements

1. **Drag-and-drop file path insertion and multi-file batching:**
   - Handle `WindowEvent::HoveredFile`, `WindowEvent::HoveredFileCancelled`, and `WindowEvent::DroppedFile` in the native client host (`src/shell.rs` and `src/remote_session/`).
   - Coalesce same-pump `WindowEvent::DroppedFile` events (flushed in `about_to_wait` or before non-drop events) into a single `ClientMessage::DropPaths` request so dropping multiple files inserts space-separated escaped paths as one bracketed-paste-aware paste sequence (`modes.paste(...)`).

2. **Pane hit-testing, hover highlight, focus switch, modal/chrome gating, and `Broadcast Input` isolation:**
   - On Windows, hit-test cursor position via `GetCursorPos` + `ScreenToClient` (converted to logical dp) against active-tab `pane_rects`.
   - While dragging files over a valid pane, show a subtle drop-target highlight overlay in `harbor-app-ui` honoring `Application Appearance Mode` and `reduced_motion`; clear the highlight on `HoveredFileCancelled`, `DroppedFile`, `Focused(false)`, or tab/topology change.
   - Dropping onto a valid pane focuses that pane if unfocused and inserts strictly into that targeted pane, isolated from `Broadcast Input` (consistent with [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md) pointer-event isolation).
   - Ignore drops when any modal overlay is open (`Confirmation Input Gate`, `Command Palette`, `Quick Save`, `Resume Overlay`) or when the cursor lies outside any active pane (such as over `tab_rail` or window chrome).

3. **Clipboard image paste fallback and `[clipboard].paste_image_path` configuration:**
   - Add `[clipboard].paste_image_path` (boolean, default `true`) to `harbor-config` with strict candidate validation on manual and watched reload ([ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md)).
   - On normal `app.paste`, check `arboard::Clipboard::get_text()` first. Only when no text is available and `[clipboard].paste_image_path` is `true`, check `arboard::Clipboard::get_image()`.
   - Encode the clipboard image as lossless PNG in the bounded temp store and send `ClientMessage::PasteImagePath` to `harbor-server`, which formats the path and writes via `modes.paste(...)` (respecting `Broadcast Input` across local panes, consistent with `PasteText`).
   - When the active pane is an SSH session (`ssh`/`ssh.exe`), refuse clipboard image injection **before** writing a temp file and show a non-blocking `NotificationCard` notice.

4. **Server-authoritative shell-aware path translation and escaping:**
   - Format and translate paths on `harbor-server` using the target session's authoritative launch provenance (aligned with [ADR 0136](../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md)):
     - **`pwsh` / `powershell`:** PowerShell single-quote literal (`'...'`, doubling `'` → `''`, quoting when spaces, metacharacters, or quotes are present).
     - **`cmd`:** Double-quote escaping (`"..."` when spaces or `cmd` metacharacters are present, safely handling trailing backslashes before the closing quote).
     - **`wsl.exe`:** Translate local Windows drive paths (`C:\foo\bar`) → `/mnt/c/foo/bar` and WSL UNC paths (`\\wsl.localhost\<distro>\...` / `\\wsl$\<distro>\...`) → `/...`, then POSIX single-quote (`'...'`, replacing `'` with `'\''`).
     - **Git Bash / MSYS (`bash`/`sh`/`zsh`, optional `.exe`):** Translate `C:\foo\bar` → `/c/foo/bar`, then POSIX single-quote.
     - **`ssh` / `ssh.exe` (non-local launcher):** Refuse both clipboard image injection and local file drag-and-drop with a non-blocking `NotificationCard` notice (no automatic upload to remote SSH hosts).
   - Defensively reject any path containing control characters (`\0`, `\r`, `\n`) so injected paths never smuggle newline execution.

5. **Bounded temp image store, isolation, cleanup, and diagnostic privacy:**
   - Store PNG files in a dedicated Harbor temp directory: `%TEMP%\harbor\clipboard-images` in Installed mode, `<portable_dir>\tmp\clipboard-images` in Portable Distribution Mode, isolated under `instances/<instance_key>/clipboard-images` for dev/named instances ([ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md)), created with a current-user Windows DACL.
   - Enforce fixed internal bounds (no extra quota/TTL/directory knobs in `config.toml`):
     - Raw RGBA decode sanity cap: `128 MiB`.
     - Encoded PNG per-image cap: `32 MiB`.
     - Directory quota: max `50` files and max `128 MiB` total size, evicting oldest files first (FIFO) before writing.
     - TTL auto-cleanup: delete files older than `24 hours` on startup and before each write; do **not** wipe the directory on clean server shutdown.
   - Name files with timestamp and random suffix (`harbor-clip-<ts>-<rand>.png`).
   - Never log clipboard image payloads or user file paths into diagnostics bundles or logs.

6. **Bilingual documentation and verification gates:**
   - Update `docs/app/configuration.md`, `docs/app/commands.md`, `docs/app/panes.md`, `docs/terminal/security.md`, and their `docs/zh-CN/` mirrors ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)).
   - Record interactive Windows drag-and-drop and clipboard image paste verification evidence, and pass `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, and `python scripts/check_docs.py` (and `pwsh -NoProfile -File scripts/dev/check_quick.ps1`).

## Solution

Split the work cleanly across configuration & bounded temp storage, IPC v18 + server-side shell-aware escaping/routing, client-side drag-and-drop hit-testing + highlight overlay, and clipboard image fallback on `app.paste`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Config & temp path helper (`harbor-config`) | `crates/harbor-config/src/{lib,parse,paths}.rs` → `harbor-server`, `harbor` client | `[clipboard].paste_image_path` TOML field; executable/home/instance context | Validated `ClipboardSettings.paste_image_path` (default `true`) and isolated `clipboard_images_dir` path |
| Bounded clipboard image store | Client paste handler → filesystem temp dir | `arboard::ImageData` (RGBA) + current timestamp + RNG | Validated, current-user-DACL lossless PNG path within `128 MiB` raw / `32 MiB` PNG / `50` files / `128 MiB` FIFO / `24h` TTL bounds; non-leaky error variants |
| IPC contract (`PROTOCOL_VERSION` 18) | `harbor` client ↔ `harbor-server` | Matching client/server builds | `ConfigUpdateDto.paste_image_path`, `PaneNodeDto::Leaf` remote-SSH flag, `ClientMessage::DropPaths { pane_id, paths }`, `ClientMessage::PasteImagePath { session_id, path }` |
| Shell-aware path escaper (`harbor-server`) | `crates/harbor-server/src/workspace/path_escape.rs` → `workspace/commands.rs` | Session launch provenance + raw local paths | Shell-translated, quoted, control-char-free path string, or typed refusal for SSH / invalid paths |
| Client drop coordinator & overlay | `src/shell.rs` + `src/remote_session` ↔ `harbor-app` / `harbor-app-ui` | `WindowEvent::HoveredFile`/`HoveredFileCancelled`/`DroppedFile`, Win32 cursor pos, active-tab `pane_rects`, modal gate state | Same-pump coalesced `DropPaths` targeting the hovered pane (focusing it, bypassing `Broadcast Input`) + drop-target highlight overlay respecting `AppearanceMode`/`reduced_motion` |

## End-to-End Tests

### Multi-file drag-and-drop onto an unfocused pane with hover highlight and `Broadcast Input` isolation
- **Given:** A split tab with two panes (`P1` focused, `P2` unfocused) and `Broadcast Input` enabled.
- **When:** The user drags two local files (`C:\tmp\a b.txt`, `C:\tmp\it's.txt`) over `P2` and releases.
- **Then:** `P2` shows the drop-target highlight while hovered; on drop, the highlight clears, focus moves to `P2`, `P2` receives one space-separated escaped paste sequence containing both paths, and `P1` receives nothing.

### Drop suppressed under modal overlay or outside active panes
- **Given:** Either a modal overlay (`Confirmation Input Gate`, `Command Palette`, `Quick Save`, or `Resume Overlay`) is open, or the cursor hovers over `tab_rail` / window chrome.
- **When:** Files are dragged over and dropped.
- **Then:** No pane highlight stays visible, no `DropPaths` IPC message is sent, and no terminal receives pasted text.

### Clipboard screenshot paste fallback, text precedence, and config disable
- **Given:** A local `pwsh` pane with `[clipboard].paste_image_path = true`.
- **When:** (a) Clipboard holds both text and image and user triggers `app.paste`; (b) clipboard holds only an image and user triggers `app.paste`; (c) `[clipboard].paste_image_path = false` is reloaded and user triggers `app.paste` with only an image.
- **Then:** (a) Text is pasted with no temp file written; (b) a PNG file is created in the isolated temp dir and its PowerShell-escaped path is injected via `modes.paste(...)`; (c) no temp file is written and paste completes as `Unchanged`.

### Shell-specific path translation and escaping
- **Given:** Panes running `pwsh`, `cmd`, `wsl.exe`, and Git Bash (`bash.exe`), plus a path containing spaces, single quotes, and backslashes (and a path containing `\n`).
- **When:** Paths are injected via drop or clipboard image paste.
- **Then:** `pwsh` receives single-quoted literal with `''`; `cmd` receives safe double-quoted escaping; `wsl.exe` receives `/mnt/<drive>/...` (or `/...` for WSL UNC) with POSIX single-quoting; Git Bash receives `/<drive>/...` with POSIX single-quoting; the `\n`-containing path is rejected without writing to PTY.

### SSH session refusal for clipboard image paste and file drag-and-drop
- **Given:** An active pane launched with `ssh` / `ssh.exe`.
- **When:** The user pastes a clipboard image or drops local files onto the SSH pane.
- **Then:** No temp PNG file is created on clipboard paste, no path is injected into the SSH PTY, and a non-blocking `NotificationCard` notice explains that remote SSH injection/upload is unsupported.

### Temp image store bounds, FIFO eviction, and 24-hour TTL cleanup
- **Given:** A temp clipboard-images directory containing stale (>24h) files and near-quota files.
- **When:** Startup cleanup runs, a >32 MiB PNG or >128 MiB raw RGBA image is attempted, and new images push count past 50 or size past 128 MiB.
- **Then:** Stale (>24h) files are removed; oversized images are rejected without corrupting existing files; oldest files are evicted FIFO before writing so count ≤ 50 and total bytes ≤ 128 MiB; clean server shutdown leaves recent files intact.

## Decisions

- **Choice:** Normal `app.paste` falls back from text to PNG clipboard image injection gated by `[clipboard].paste_image_path` (default `true`); SSH refuses before writing a temp file.
- **Reason/source:** Settled in `grimoire-refine` (2026-12-24, A1); [ADR 0138](../adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md).
- **Choice:** Server-authoritative shell-aware escaping and path translation (`pwsh`/`powershell`, `cmd`, `wsl.exe`, Git Bash, `ssh` refusal, control-char guard) over `harbor-ipc` v18.
- **Reason/source:** Settled in `grimoire-refine` (2026-12-24, A2); [ADR 0136](../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md), [ADR 0138](../adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md).
- **Choice:** Win32 cursor hit-testing onto hovered pane with overlay, focus switch, same-pump multi-file coalescing, modal/chrome suppression, and `Broadcast Input` isolation for drops.
- **Reason/source:** Settled in `grimoire-refine` (2026-12-24, A3); [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0138](../adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md).
- **Choice:** Fixed internal bounds (`128 MiB` raw RGBA, `32 MiB` PNG, `50` files / `128 MiB` FIFO, `24h` TTL on startup and write, no wipe on clean exit), portable/instance isolation, and current-user Windows DACL.
- **Reason/source:** Settled in `grimoire-refine` (2026-12-24, A4); [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md), [ADR 0138](../adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md).

## Test Plan

- **Unit tests (`harbor-config`):** `[clipboard].paste_image_path` default/explicit/invalid parsing, strict reload rejection, and installed/portable/instance temp path resolution.
- **Unit tests (image store):** PNG encoding roundtrip, `128 MiB` raw / `32 MiB` PNG rejection, `50`-file and `128 MiB` FIFO eviction, `24h` TTL cleanup, unique filename generation, and current-user DACL creation on Windows.
- **Unit tests (`harbor-server` `path_escape.rs`):** exhaustive quoting & translation tests for `pwsh`/`powershell`, `cmd`, `wsl.exe` (drive + WSL UNC), Git Bash, `ssh`/`ssh.exe` refusal, and `\0`/`\r`/`\n` rejection.
- **IPC & workspace tests:** `harbor-ipc` v18 codec roundtrip, `DropPaths` focus-switch + `Broadcast Input` isolation, `PasteImagePath` local broadcast + SSH refusal, and quiet error notices.
- **Client & UI tests:** Same-pump drop coalescing, modal/chrome suppression, and drop-target highlight overlay state transitions (`HoveredFile`, `HoveredFileCancelled`, `DroppedFile`, `Focused(false)`, topology change).
- **Interactive Windows verification:** Record evidence of real single/multi-file Explorer drag-and-drop (unfocused pane, hover highlight, shell quoting) and real screenshot paste (Snipping Tool / `Win+Shift+S` into local shell and CLI agent, plus SSH refusal notice).
- **CI gates:** `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, `python scripts/check_docs.py`, and `pwsh -NoProfile -File scripts/dev/check_quick.ps1`.

## Out of Scope

- Automatic upload of dropped files or clipboard screenshots to remote SSH hosts (explicit non-goal of Issue [#265](https://github.com/wangjq4214/harbor/issues/265)).
- Windows Explorer `CF_HDROP` clipboard file paste.
- Exposing temp directory path, file/byte quotas, or TTL overrides in `config.toml`.
- Non-PNG clipboard image encoding formats (e.g., JPEG/WebP).
- Inline Kitty graphics rendering of pasted screenshots inside the terminal grid.
