# OSC 9;9 / OSC 7 Working-Directory Reporting and Active-Pane Path Inheritance

**Source:** [Spec 0070](../../spec/0070-osc99-cwd-and-active-pane-inheritance.md), GitHub Issue [#291](https://github.com/wangjq4214/harbor/issues/291), [ADR 0128](../../adr/0128-osc99-working-directory-and-active-pane-inheritance.md)
**Ticket folder:** `.grimoire/ticket/0003-osc99-cwd-and-active-pane-inheritance/`

## Overview

Support Windows-standard `OSC 9;9` working-directory reporting alongside `OSC 7` without falling back to `OSC 9` notifications, keep strict local-only validation and ancestor handle pinning via `harbor_pty::local_directory`, and prioritize validated active-pane CWD on pane splits and same-group new tabs even when `[shell].directory` or `group.default_directory` is configured.

## Delivery Surfaces

- **Terminal parser & PTY validation (`harbor-terminal`, `harbor-pty`):** Strictly reserved `OSC 9;9` parser in `osc9.rs` routed through `osc.rs` into `WorkingDirectoryMetadata`, `WorkingDirectoryReset`, unit tests, and `local_directory` safety verification.
- **Server workspace launch resolution (`harbor-server`):** Updated `resolve_split_command`, `shell_command_for_group`, and `create_tab_in_group` with pinned `LocalDirectory` lifetime across `spawn_session`, updated precedence rules, visible error on invalid `group.default_directory`, and workspace tests.
- **Documentation & verification (`docs/`, `docs/zh-CN/`):** Updated `vt.md`, `security.md`, and `configuration.md` (EN + ZH) plus repo quality gates.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Server workspace tests and runtime inheritance of `OSC 9;9` depend on `osc9.rs`/`osc.rs` emitting `WorkingDirectoryMetadata` / `WorkingDirectoryReset` and passing `harbor_pty::local_directory` validation |
| T0001 | T0003 | Terminal and security docs (`vt.md`, `security.md`) must reflect the exact delivered `OSC 9;9` grammar, bounds, and rejection rules |
| T0002 | T0003 | Configuration docs (`configuration.md`) and final full quality gates depend on the delivered server split/group precedence behavior and passing workspace tests |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001, T0002 | Shared `WorkingDirectoryMetadata` contract and `harbor_pty::local_directory` signature | Keep `WorkingDirectoryMetadata { host, path }` platform-neutral and avoid changing `harbor_pty::local_directory`'s public signature unnecessarily. |
| T0002 | Existing `harbor-server` test assertions encoding superseded `[shell].directory > OSC 7` precedence | Update superseded assertions in `crates/harbor-server/src/workspace/tests.rs` alongside new `OSC 9;9`, tab-group, and failure-path tests. |

## Recommended Order

1. `T0001` — `OSC 9;9` parser, strict reservation, `OSC 7` coexistence, and `local_directory` validation tests.
2. `T0002` — `harbor-server` active-pane-first split and same-group new-tab inheritance + workspace tests.
3. `T0003` — EN/ZH terminal, security, and configuration docs + full local quality gates.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-osc99-working-directory-parser-and-local-validation.md](./T0001-osc99-working-directory-parser-and-local-validation.md) | Bounded `OSC 9;9` parser with strict reservation (no notification fallback), `OSC 7` coexistence, and `harbor_pty::local_directory` validation tests |
| T0002 | [T0002-prioritize-active-pane-cwd-inheritance-in-server-workspace.md](./T0002-prioritize-active-pane-cwd-inheritance-in-server-workspace.md) | `harbor-server` split-pane and same-group new-tab active-pane CWD precedence with pinned handles, visible broken-group-dir failure, and workspace tests |
| T0003 | [T0003-update-terminal-security-config-docs-and-verify-gates.md](./T0003-update-terminal-security-config-docs-and-verify-gates.md) | Updated EN/ZH `vt.md`, `security.md`, and `configuration.md` plus passing repo quality gates |
