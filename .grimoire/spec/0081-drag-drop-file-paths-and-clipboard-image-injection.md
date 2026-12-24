# Drag-and-Drop File Path Insertion and Clipboard Image Path Injection

**Spec ID:** 0081
**Status:** Implemented (commit 9f195215, PR #365); interactive Windows verification outstanding
**Date:** 2026-12-24
**Sources:** [Issue #265](https://github.com/wangjq4214/harbor/issues/265), [ADR 0138](../adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md)

## Implemented Contract Summary

Coordinate hit-tested local file drag-and-drop (same-pump coalescing, pane hover highlight, target focus switch, `Broadcast Input` isolation, modal/chrome suppression), text-first `app.paste` clipboard screenshot fallback gated by `[clipboard].paste_image_path` (default `true`), server-authoritative shell-aware path translation/escaping (`pwsh`/`powershell`, `cmd`, `wsl.exe`, Git Bash; SSH refusal without upload; control-character rejection) over `harbor-ipc` v18, and bounded current-user-DACL temp PNG storage (`128 MiB` raw / `32 MiB` PNG / `50` files / `128 MiB` FIFO / `24h` TTL) are implemented across `harbor-config`, `harbor-ipc`, `harbor-server`, `harbor-app`, `harbor-app-ui`, and `src/`. User and security contracts are documented in [panes.md](../../docs/app/panes.md), [configuration.md](../../docs/app/configuration.md), [commands.md](../../docs/app/commands.md), and [security.md](../../docs/terminal/security.md) (plus `docs/zh-CN/` mirrors); architectural rationale and domain definitions live in [ADR 0138](../adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md) and [CONTEXT.md](../CONTEXT.md#file-path--clipboard-image-injection).

## Outstanding Manual Verification

Automated unit, codec, workspace, and UI state tests cover config validation, image store bounds/eviction/TTL, shell quoting/translation, SSH refusal, drop coalescing, and highlight transitions. The following interactive Windows checks remain pending:

- Single- and multi-file Windows Explorer drag-and-drop onto an unfocused pane in a split tab (`pwsh`, `cmd`, `wsl.exe`, Git Bash), verifying hover highlight, focus switch, shell-aware quoting, and `Broadcast Input` isolation.
- Real screenshot paste (`Win+Shift+S` / Snipping Tool) via `app.paste` into a local pane / CLI coding agent.
- SSH pane refusal notice on both file drag-and-drop and clipboard image paste with no temp PNG created.
- Drop suppression while a modal overlay is open or when the cursor is over `tab_rail` / window chrome.
