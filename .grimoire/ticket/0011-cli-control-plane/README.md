# CLI Control Plane (`harbor ctl`)

**Source:** [Issue #263](https://github.com/wangjq4214/harbor/issues/263), [Spec 0082](../../spec/0082-cli-control-plane.md), [ADR 0139](../../adr/0139-cli-control-plane-over-harbor-ipc.md)
**Ticket folder:** `.grimoire/ticket/0011-cli-control-plane/`

## Overview

Delivers a scriptable `harbor.exe ctl` CLI control plane (`ls`, `new`, `split`, `send`, `capture`, `focus`, with `--json` output) over a non-displacing one-shot `ConnectMode::Control` exchange on the existing local Windows Named Pipe (`harbor-ipc` v19), respecting Installed/Portable/Dev/Named-Instance isolation, injecting `HARBOR_PANE_ID` into child PTYs, enforcing surgical single-pane `send` and strictly read-only plain-text `capture`, excluding `Floating Scratchpad Terminal` in v1, and shipping bilingual user documentation.

## Delivery Surfaces

- `crates/harbor-ipc` — `PROTOCOL_VERSION` bump (`18` → `19`), `ConnectMode::Control`, and control request/response/error DTOs.
- `crates/harbor-pty` — child PTY environment support for `HARBOR_PANE_ID` injection.
- `crates/harbor-terminal` — strictly read-only plain-text capture APIs (visible viewport, tail `N` lines including primary scrollback, latest `OSC 133` command output) without mutating selection or `view_offset`.
- `crates/harbor-server` — `ConnectMode::Control` handler in `runtime.rs`, workspace control ops (`ls`, `new`, `split`, `send`, `capture`, `focus`), live GUI sync, `HARBOR_PANE_ID` assignment at spawn, surgical `send`, and v1 scratchpad exclusion.
- `src/` — `src/cli.rs`, `src/ctl.rs`, `src/ipc_client.rs`, `src/main.rs` implementation of `harbor ctl`, `--json` formatting via `harbor-config::state_json`, exit codes (`0`/`1`/`2`), fail-fast connection, and Windows best-effort `AttachConsole(ATTACH_PARENT_PROCESS)`.
- `docs/app/` & `docs/zh-CN/app/` — bilingual CLI documentation and final quality-gate verification.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Server control dispatcher and workspace operations consume the `harbor-ipc` v19 control DTOs, `HARBOR_PANE_ID` spawn wiring, and `harbor-terminal` read-only capture APIs. |
| T0001 | T0003 | `src/ctl.rs` and `src/ipc_client.rs` encode/decode `ConnectMode::Control` wire types defined in T0001. |
| T0002 | T0003 | End-to-end CLI/IPC/pipe-isolation integration tests require the live server control dispatcher implemented in T0002. |
| T0003 | T0004 | User documentation and full workspace quality-gate verification cover the finalized CLI flags, outputs, and tests delivered in T0003. |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001, T0002 | `PROTOCOL_VERSION` bump (`18` → `19`) affects handshake tests across `harbor-ipc`, `harbor-server`, and `src/` | Keep `T0001` wire types additive and update handshake version assertions cleanly as `T0001` → `T0002` → `T0003` land sequentially. |
| T0002, T0003 | Shared `ConnectMode::Control` response shapes and JSON field names | Freeze DTO field semantics in `T0001` matching Spec 0082 before server and CLI implementation. |
| T0004 | Issue #263 cites `python scripts/check_docs.py` while the repo script lives at `scripts/docs/check_docs.py` | Run `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (which invokes `python scripts/docs/check_docs.py`). |

## Recommended Order

`T0001` → `T0002` → `T0003` → `T0004` (strictly linear along the protocol/primitive → server → CLI → docs/verification dependency chain).

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-ipc-control-protocol-and-pane-id-injection.md](./T0001-ipc-control-protocol-and-pane-id-injection.md) | `harbor-ipc` v19 control contract, `HARBOR_PANE_ID` child-PTY support, and read-only `harbor-terminal` capture APIs |
| T0002 | [T0002-server-control-dispatcher-and-workspace-ops.md](./T0002-server-control-dispatcher-and-workspace-ops.md) | `harbor-server` `ConnectMode::Control` handler, workspace ops, live GUI sync, surgical `send`, and v1 scratchpad exclusion |
| T0003 | [T0003-harbor-ctl-cli-json-and-console-attach.md](./T0003-harbor-ctl-cli-json-and-console-attach.md) | `harbor.exe ctl` CLI parser, `--json` output, exit codes, `AttachConsole`, fail-fast client, and CLI/isolation integration tests |
| T0004 | [T0004-bilingual-cli-docs-and-quality-gates.md](./T0004-bilingual-cli-docs-and-quality-gates.md) | Bilingual `docs/app/` and `docs/zh-CN/app/` CLI docs and full workspace quality-gate verification |
