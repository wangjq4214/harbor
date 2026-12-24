# Bilingual Documentation and Interactive Windows Verification

**Ticket ID:** T0005
**Source:** [Spec 0081](../../spec/0081-drag-drop-file-paths-and-clipboard-image-injection.md), [ADR 0138](../../adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md), GitHub Issue [#265](https://github.com/wangjq4214/harbor/issues/265)
**Status:** In Progress

## Goal

Update bilingual EN/ZH user and security documentation for drag-and-drop file path insertion and clipboard image path injection, record interactive Windows verification evidence, and pass every quality gate required by Issue `#265`.

## Affected Surfaces

- `docs/app/configuration.md` and `docs/zh-CN/app/configuration.md` — document `[clipboard].paste_image_path` (default `true`) and hot-reload semantics.
- `docs/app/commands.md` and `docs/zh-CN/app/commands.md` — document `app.paste` text-first clipboard image fallback and SSH refusal notice.
- `docs/app/panes.md` and `docs/zh-CN/app/panes.md` — document drag-and-drop pane hit-testing, hover highlight, focus switch, multi-file coalescing, modal/chrome suppression, and `Broadcast Input` isolation.
- `docs/terminal/security.md` and `docs/zh-CN/terminal/security.md` — document shell-aware escaping, control-char rejection, remote SSH non-upload refusal, bounded current-user-DACL temp image store (`128 MiB` raw / `32 MiB` PNG / `50` files / `128 MiB` FIFO / `24h` TTL), and diagnostics privacy.

## Approach

- Follow [ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md) so English and Simplified Chinese docs stay structurally aligned.
- Run and record real interactive Windows verification evidence covering:
  1. Single-file and multi-file Explorer drag-and-drop onto an unfocused pane in a split tab (confirm hover highlight, focus switch, `Broadcast Input` isolation, and proper shell quoting across `pwsh`, `cmd`, `wsl.exe`, and/or Git Bash).
  2. Real screenshot paste (`Win+Shift+S` / clipboard image) via `app.paste` into a local pane and/or CLI coding agent (confirm PNG creation in isolated temp dir and readable injected path).
  3. Refusal notice on an SSH pane with no temp PNG created.
  4. Modal overlay / `tab_rail` drop suppression.
- Run full quality gates specified by Issue `#265` and the repository `AGENTS.md`:
  - `cargo fmt --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `python scripts/check_docs.py`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`

## Dependencies and Coordination

- **Blocked by:** `T0003` and `T0004` (requires completed drag-and-drop and clipboard image paste behavior).
- **Blocks:** None.
- **Coordination risks:** None once `T0003` and `T0004` are merged.

## Acceptance

- [x] EN and ZH-CN documentation updated for `configuration.md`, `commands.md`, `panes.md`, and `security.md` accurately describing shipped behavior and non-goals.
- [ ] Interactive Windows drag-and-drop and clipboard image paste verification evidence is recorded.
- [x] `cargo fmt --check`, `check_docs.py`, `check_quick.ps1`, `dx12-warp` GPU suite, touched-crate unit/E2E tests, and `--no-deps` clippy on touched crates pass (baseline-only items noted: `harbor-widget-macros` `trybuild` rustc diagnostic formatting, `harbor-app/src/workspace.rs:658` `nonminimal_bool`, `harbor-terminal/src/scrollbar_geometry.rs` `dead_code`).

## Out of Scope

- Unrelated documentation edits or features outside Issue `#265`.
- Automatic upload to remote SSH hosts.
