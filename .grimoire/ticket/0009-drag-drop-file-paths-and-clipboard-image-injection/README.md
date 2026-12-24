# Drag-and-Drop File Path Insertion and Clipboard Image Path Injection

**Source:** [Spec 0080](../../spec/0080-drag-drop-file-paths-and-clipboard-image-injection.md), [ADR 0137](../../adr/0137-drag-drop-file-paths-and-clipboard-image-injection.md), GitHub Issue [#265](https://github.com/wangjq4214/harbor/issues/265)
**Ticket folder:** `.grimoire/ticket/0009-drag-drop-file-paths-and-clipboard-image-injection/`

## Overview

Implement coordinate hit-tested local file drag-and-drop insertion (multi-file coalesced, hover highlighted, focusing the target pane, isolated from `Broadcast Input`) and text-first `app.paste` fallback for clipboard screenshots (PNG inside a bounded, current-user-DACL, portable/instance-isolated temp store), backed by server-authoritative shell-aware path translation/escaping (`pwsh`/`powershell`, `cmd`, `wsl.exe`, Git Bash) and SSH refusal over `harbor-ipc` (`PROTOCOL_VERSION` 17).

## Delivery Surfaces

- **Config & bounded temp image store (`harbor-config`, client module):** `[clipboard].paste_image_path` (default `true`), installed/portable/instance-isolated temp directory helper, current-user Windows DACL, `128 MiB` raw RGBA / `32 MiB` PNG caps, `50` files / `128 MiB` FIFO eviction, and `24h` TTL cleanup.
- **IPC v17 & server workspace (`harbor-ipc`, `harbor-server`):** `PROTOCOL_VERSION` 16 → 17 (`ConfigUpdateDto.paste_image_path`, `PaneNodeDto::Leaf` remote-SSH flag, `ClientMessage::DropPaths`, `ClientMessage::PasteImagePath`), `crates/harbor-server/src/workspace/path_escape.rs`, and server routing (`DropPaths` isolated from `Broadcast Input`; `PasteImagePath` broadcasting across local panes while refusing SSH).
- **Client drag-and-drop & overlay (`src/`, `harbor-app`, `harbor-app-ui`):** `WindowEvent::HoveredFile`/`HoveredFileCancelled`/`DroppedFile` handling, same-pump multi-file coalescing, Win32 `GetCursorPos` + `ScreenToClient` hit-testing against `pane_rects`, drop-target highlight overlay, and modal/chrome suppression.
- **Client clipboard image paste (`src/remote_session/`):** Text-first `handle_paste_command` fallback to PNG temp store + `ClientMessage::PasteImagePath`, pre-write SSH refusal notice, and non-blocking startup `24h` TTL cleanup.
- **Bilingual docs & verification (`docs/`, interactive Windows QA):** EN/ZH updates to `configuration.md`, `commands.md`, `panes.md`, and `security.md`, interactive Windows drag-and-drop/screenshot evidence, and full Issue `#265` quality gates.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | `ConfigUpdateDto.paste_image_path` wires `ClipboardSettings.paste_image_path` from `harbor-config` |
| T0002 | T0003 | Client drop handler sends `ClientMessage::DropPaths` introduced in `harbor-ipc` v17 |
| T0001, T0002 | T0004 | Clipboard image fallback consumes the bounded temp image store (`T0001`) plus `ConfigUpdateDto.paste_image_path`, remote-SSH leaf metadata, and `ClientMessage::PasteImagePath` (`T0002`) |
| T0003, T0004 | T0005 | Bilingual documentation, interactive Windows QA evidence, and full CI gates verify the completed end-to-end feature |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0003, T0004 | Shared files under `src/remote_session/` (e.g., `src/remote_session.rs`, `src/remote_session/commands.rs`) | Run in parallel only with clear function ownership (`T0003` owns drop events/coalescing/hit-test state; `T0004` owns `handle_paste_command` fallback, config sync field, and startup TTL cleanup), or sequence `T0003` before `T0004` |
| T0001–T0005 | `harbor-ipc` `PROTOCOL_VERSION` 17 bump breaks old client/server binaries | Keep protocol version bump and all workspace callers updated together inside `T0002` |

## Recommended Order

1. `T0001` — `[clipboard].paste_image_path` config, isolated temp dir helper, and bounded PNG image store.
2. `T0002` — `harbor-ipc` v17 contract, server `path_escape.rs`, and `DropPaths`/`PasteImagePath` handlers.
3. `T0003` & `T0004` (parallel-with-coordination or sequential) — Windows drag-and-drop targeting + overlay (`T0003`), and clipboard image paste fallback + startup cleanup (`T0004`).
4. `T0005` — Bilingual docs, interactive Windows verification evidence, and Issue `#265` quality gates.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-clipboard-config-and-bounded-image-store.md](./T0001-clipboard-config-and-bounded-image-store.md) | Add `[clipboard].paste_image_path`, isolated temp path helper, and bounded current-user-DACL PNG image store with unit tests |
| T0002 | [T0002-shell-aware-path-escaping-and-ipc-contract.md](./T0002-shell-aware-path-escaping-and-ipc-contract.md) | Bump `harbor-ipc` to v17, implement server-authoritative shell-aware path escaping & SSH refusal, and wire `DropPaths` / `PasteImagePath` handlers |
| T0003 | [T0003-windows-drag-drop-pane-targeting-and-overlay.md](./T0003-windows-drag-drop-pane-targeting-and-overlay.md) | Wire `winit` file drop events, same-pump coalescing, Win32 cursor hit-testing, modal/chrome suppression, and pane drop-target highlight overlay |
| T0004 | [T0004-clipboard-image-paste-fallback-and-startup-cleanup.md](./T0004-clipboard-image-paste-fallback-and-startup-cleanup.md) | Implement text-first `app.paste` clipboard image fallback with pre-write SSH refusal notice and non-blocking startup `24h` TTL cleanup |
| T0005 | [T0005-bilingual-docs-and-interactive-verification.md](./T0005-bilingual-docs-and-interactive-verification.md) | Update EN/ZH user/security docs, record interactive Windows drag-and-drop & screenshot paste verification evidence, and pass all Issue `#265` gates |
