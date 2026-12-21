# Update Terminal, Security, and Configuration Docs and Verify Gates

**Ticket ID:** T0003
**Source:** [Spec 0070](../../spec/0070-osc99-cwd-and-active-pane-inheritance.md), GitHub Issue [#291](https://github.com/wangjq4214/harbor/issues/291), [ADR 0128](../../adr/0128-osc99-working-directory-and-active-pane-inheritance.md)
**Status:** In Progress

## Goal

Update Harbor's English and Simplified Chinese documentation for delivered `OSC 9;9` reporting, `OSC 9` notification exclusion, and active-pane-first directory inheritance precedence, and pass the repository's local quality gates.

## Affected Surfaces

- `docs/terminal/vt.md` and `docs/zh-CN/terminal/vt.md` — document `OSC 9;9` alongside `OSC 7` and update `OSC 9` notification exclusion (`9;4;...` and `9;9;...`).
- `docs/terminal/security.md` and `docs/zh-CN/terminal/security.md` — document `OSC 9;9` bounds (`2048`-byte unquoted path cap, raw UTF-8, no percent-decoding, strict reservation with no notification fallback, `harbor_pty::local_directory` pinning).
- `docs/app/configuration.md` and `docs/zh-CN/app/configuration.md` — update split-pane, same-group new-tab, non-active/empty-group new-tab, ungrouped `NewTab`, and Named Session Profile directory precedence to reflect `OSC 9;9` / `OSC 7` and active-pane priority over `[shell].directory` and `group.default_directory`.

## Approach

- Keep EN and `zh-CN` docs strictly aligned with the behavior implemented in T0001 and T0002 (no speculative flags or unimplemented behavior).
- Note explicitly that Harbor does not rewrite user PowerShell/bash profile files or require `scripts/shell/harbor-project.ps1` for standard `OSC 9;9` / `OSC 7` emitters.
- Verify formatting, doc link/consistency checks, layout checks, Clippy, and workspace tests.

## Dependencies and Coordination

- **Blocked by:** T0001 (delivered `OSC 9;9` parser grammar and bounds), T0002 (delivered server split/group precedence behavior and tests).
- **Blocks:** None.
- **Coordination risks:** Ensure `docs/zh-CN/` counterparts match updated EN tables and precedence lines so `check_docs.py` passes cleanly.

## Acceptance

- [x] `docs/terminal/vt.md` and `docs/zh-CN/terminal/vt.md` accurately document `OSC 9;9` alongside `OSC 7` and note `9;9;...` exclusion from `OSC 9` notifications.
- [x] `docs/terminal/security.md` and `docs/zh-CN/terminal/security.md` document `OSC 9;9` limits, control-char/quote/UNC/device rejection, no notification fallback, and `local_directory` pinning.
- [x] `docs/app/configuration.md` and `docs/zh-CN/app/configuration.md` accurately reflect split-pane, same-group new-tab, empty/non-active-group new-tab, ungrouped `NewTab`, and Named Session Profile precedence.
- [x] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes.
- [ ] `cargo clippy --all-targets --all-features -- -D warnings` passes.
- [ ] `cargo test --workspace` passes.

## Out of Scope

- Production Rust code changes or new features beyond T0001/T0002.
- Modifying user shell profiles on disk.
