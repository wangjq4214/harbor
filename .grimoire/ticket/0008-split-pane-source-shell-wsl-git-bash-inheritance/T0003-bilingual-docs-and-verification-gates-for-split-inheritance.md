# Bilingual Docs and Verification Gates for Split Inheritance

**Ticket ID:** T0003
**Source:** [Spec 0079](../../spec/0079-split-pane-source-shell-wsl-git-bash-inheritance.md), [ADR 0136](../../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md), GitHub Issues [#302](https://github.com/wangjq4214/harbor/issues/302) and [#312](https://github.com/wangjq4214/harbor/issues/312)
**Status:** Done

## Goal

Align English and Chinese external documentation strictly with the `#312` implementation (without spilling `#310` or `#311` claims) and pass repository quality and test gates.

## Affected Surfaces

- `docs/app/configuration.md` and `docs/zh-CN/app/configuration.md` — document profile-aware split inheritance, `group.default_directory > initial_directory` precedence, allowlisted `\\wsl.localhost\...` / `\\wsl$\...` usage, WSL `OSC 7` local hostnames, and Git Bash `/c/...` symmetry.
- `docs/terminal/vt.md` and `docs/zh-CN/terminal/vt.md` — document allowlisted WSL UNC paths in `OSC 9;9` (strictly for `wsl.exe --cd`, never as Win32 local directories).
- `docs/terminal/security.md` and `docs/zh-CN/terminal/security.md` — update the `OSC 9;9` row for allowlisted WSL UNC paths without changing reparse-point claims (`#311`).

## Approach

- Keep EN and `zh-CN` edits strictly scoped to `#312` ([ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md)). Do not mention `TERM_PROGRAM` injection (`#310`) or controlled local reparse points (`#311`) in the `#312` branch.
- Run `pwsh -NoProfile -File scripts/dev/check_quick.ps1` and `cargo test --workspace`.

## Dependencies and Coordination

- **Blocked by:** `T0002` (documentation and verification must match the finished `#312` implementation).
- **Blocks:** None.
- **Coordination risks:** Shared EN/ZH docs with `#310` and `#311`; keep hunks minimal and localized to their respective rows/bullets to simplify rebase after whichever PR merges first.

## Acceptance

- [x] EN and `zh-CN` `configuration.md`, `vt.md`, and `security.md` accurately reflect `#312` with zero conflicting claims about `initial_directory > group.default_directory` and zero `#310`/`#311` spillover.
- [x] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes.
- [x] Affected crate tests pass (`harbor-terminal`, `harbor-pty`, `harbor-server --lib`; see PR verification notes for host-profile flake on `shell_directory_override_and_prompt_navigation_across_resize_and_alt_screen` and baseline `harbor-widget-macros --test ui` trybuild diff).

## Out of Scope

- Editing docs for `TERM_PROGRAM` (`#310`) or local reparse points (`#311`).
- Merging `#310` or `#311` changes into the `#312` branch.
