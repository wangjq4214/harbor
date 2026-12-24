# Clipboard Image Paste Fallback and Startup Cleanup

**Ticket ID:** T0004
**Source:** [Spec 0080](../../spec/0080-drag-drop-file-paths-and-clipboard-image-injection.md), [ADR 0137](../../adr/0137-drag-drop-file-paths-and-clipboard-image-injection.md), GitHub Issue [#265](https://github.com/wangjq4214/harbor/issues/265)
**Status:** Done

## Goal

Extend `handle_paste_command` so normal `app.paste` checks clipboard text first and falls back to PNG clipboard image injection when `[clipboard].paste_image_path` is enabled, refusing SSH sessions **before** writing a temp file with a non-blocking `NotificationCard` notice, and run non-blocking `24h` TTL cleanup on startup.

## Affected Surfaces

- `src/remote_session.rs` — track latest accepted `paste_image_path: bool` from `ConfigUpdateDto` and per-pane `is_remote_ssh` metadata from topology updates; trigger non-blocking startup `24h` TTL cleanup of the isolated clipboard-images directory.
- `src/remote_session/commands.rs` — update `handle_paste_command` for text-first fallback to `arboard::Clipboard::get_image()`, pre-write SSH check with non-blocking `NotificationCard` notice, bounded image store write, and `ClientMessage::PasteImagePath`.
- Focused tests verifying text-first precedence, disabled config toggle, pre-write SSH refusal, and non-leaky error handling.

## Approach

- Always attempt `arboard::Clipboard::get_text()` first; if text is present (matching existing `PasteDisposition` / confirmation flow), inject text without touching `get_image()` or the temp directory.
- When no text is available:
  - If `paste_image_path` is `false`, complete cleanly as `CommandCompletion::Unchanged` without writing any file.
  - If the active pane has `is_remote_ssh == true`, refuse **before** calling the image store / writing any PNG file and display a non-blocking `NotificationCard` notice explaining that remote SSH image injection/upload is unsupported.
  - Otherwise, read `arboard::Clipboard::get_image()`, pass RGBA data through the bounded temp image store (`T0001`), and send `ClientMessage::PasteImagePath { session_id, path }`.
  - On oversized image, encode failure, or I/O error, emit a non-blocking `NotificationCard` error notice without logging image bytes or user paths.
- Run `24h` TTL cleanup on startup (e.g., detached background thread so startup latency stays unaffected); do **not** wipe recent files on clean exit.

## Dependencies and Coordination

- **Blocked by:** `T0001` (bounded temp image store and `[clipboard].paste_image_path`) and `T0002` (`ConfigUpdateDto.paste_image_path`, `is_remote_ssh`, `ClientMessage::PasteImagePath`).
- **Blocks:** `T0005` (bilingual docs, interactive Windows QA, and full CI gates).
- **Coordination risks:** Shares `src/remote_session/` with `T0003`; keep `T0004` scoped to `handle_paste_command`, config/remote-SSH tracking, and startup TTL cleanup.

## Acceptance

- [x] Clipboard containing both text and image pastes text without creating any temp PNG file.
- [x] Clipboard containing only an image creates a PNG in the isolated temp dir and sends `ClientMessage::PasteImagePath` when `[clipboard].paste_image_path = true`.
- [x] When `[clipboard].paste_image_path = false` (including after hot reload), no temp file is created and `app.paste` returns `Unchanged`.
- [x] On an SSH pane (`is_remote_ssh == true`), image paste refuses **before** writing any temp file and shows a non-blocking `NotificationCard` notice.
- [x] Oversized/encode/I/O failures surface a non-blocking notice without leaking clipboard contents or file paths into diagnostics/logs.
- [x] Startup triggers non-blocking `24h` TTL cleanup without wiping recent files on exit.

## Out of Scope

- Drag-and-drop file path targeting and hover overlay (`T0003`).
- `CF_HDROP` clipboard file paste or non-PNG image formats.
- Automatic upload of screenshots to remote SSH hosts.
