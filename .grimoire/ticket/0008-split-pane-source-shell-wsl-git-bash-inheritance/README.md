# Split-Pane Source-Shell Inheritance and WSL/Git Bash Path Handling

**Source:** [Spec 0079](../../spec/0079-split-pane-source-shell-wsl-git-bash-inheritance.md), [ADR 0136](../../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md), GitHub Issues [#302](https://github.com/wangjq4214/harbor/issues/302) and [#312](https://github.com/wangjq4214/harbor/issues/312)
**Ticket folder:** `.grimoire/ticket/0008-split-pane-source-shell-wsl-git-bash-inheritance/`

## Overview

Fix split-pane source-shell inheritance, directory precedence, WSL `--cd` / `OSC 7` local-host / allowlisted `OSC 9;9` WSL UNC handling, Git Bash `/c/...` path-translation symmetry, and quiet CWD output draining on a dedicated branch/PR strictly scoped to `#312`.

## Delivery Surfaces

- **Parser & PTY host boundary (`harbor-terminal`, `harbor-pty`):** Allowlisted `\\wsl.localhost\...` / `\\wsl$\...` parsing in `osc9.rs`, re-exporting `is_local_host` from `harbor_pty::local_directory`, and verifying `wsl.localhost` remains rejected as a Win32 local directory.
- **Server workspace (`harbor-server`):** New `crates/harbor-server/src/workspace/shell_inherit.rs` wired into `session.rs`, `workspace.rs`, and `topology.rs`, plus focused unit and workspace tests.
- **Bilingual docs & verification (`docs/`, scripts):** Scoped EN/ZH updates to `configuration.md`, `vt.md`, and `security.md`, followed by `check_quick.ps1` and `cargo test --workspace`.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Server WSL handling in `shell_inherit.rs` depends on normalized `wsl.localhost` `OSC 9;9` metadata and the exported `harbor_pty::local_directory::is_local_host` helper |
| T0002 | T0003 | Final bilingual documentation and full workspace verification gates reflect the implemented `#312` behavior |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001–T0003 vs. `#310` / `#311` | Shared docs (`docs/app/configuration.md`, `docs/terminal/vt.md`, `docs/terminal/security.md` and `docs/zh-CN/` mirrors) and `crates/harbor-pty/src/local_directory.rs` | Keep `#310`, `#311`, and `#312` on three separate branches/PRs. Scope `T0001`'s `local_directory.rs` change strictly to exposing `is_local_host` and testing `wsl.localhost` rejection (do not mix in reparse-point logic from `#311`), and scope `T0003` docs strictly to `#312` claims |

## Recommended Order

1. `T0001` — `OSC 9;9` WSL UNC allowlist (`harbor-terminal`) and `is_local_host` export (`harbor-pty`).
2. `T0002` — Profile-aware split inheritance, `group.default_directory > initial_directory` precedence, WSL `--cd`/`OSC 7` host handling, Git Bash `/c/...` symmetry, quiet CWD draining, and tests (`harbor-server`).
3. `T0003` — Scoped bilingual docs and workspace verification gates.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-osc99-wsl-unc-allowlist-and-local-host-helper.md](./T0001-osc99-wsl-unc-allowlist-and-local-host-helper.md) | Allowlist `\\wsl.localhost\...` / `\\wsl$\...` in `osc9.rs`, export `is_local_host` from `harbor-pty`, and verify `wsl.localhost` stays rejected as a Win32 local directory |
| T0002 | [T0002-split-source-shell-precedence-wsl-and-git-bash-inheritance.md](./T0002-split-source-shell-precedence-wsl-and-git-bash-inheritance.md) | Implement profile-aware split inheritance, fixed directory precedence, WSL `OSC 7` local-host & complete `wsl_options_end`, Git Bash `/c/...` symmetry, quiet CWD draining, and tests |
| T0003 | [T0003-bilingual-docs-and-verification-gates-for-split-inheritance.md](./T0003-bilingual-docs-and-verification-gates-for-split-inheritance.md) | Update EN/ZH docs strictly for `#312` and pass `check_quick.ps1` and `cargo test --workspace` |
