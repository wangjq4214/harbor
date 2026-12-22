# Dev and Named-Instance Server Isolation

**Source:** [Spec 0074](../../spec/0074-dev-and-named-instance-server-isolation.md), [ADR 0131](../../adr/0131-dev-and-named-instance-server-isolation.md)
**Ticket folder:** `.grimoire/ticket/0006-dev-and-named-instance-server-isolation/`

## Overview

Eliminate `harbor-server` startup conflicts across daily-driver Installed Harbor vs dev builds, stale resident dev servers on rebuild, parallel worktrees/`debug` vs `release` runs, and automated tests/verification scripts — while preserving release Installed single-instance semantics ([ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md)), Portable precedence ([ADR 0057](../../adr/0057-windows-installation-and-portable-isolation.md)), and shared `~/.harbor/config.toml` convenience.

## Delivery Surfaces

- **IPC & binaries (`harbor-ipc`, `harbor-config`, `harbor-server`, `harbor`):** Deterministic endpoint precedence (`pipe > instance > portable > debug-dev > installed`), `--instance`/`HARBOR_INSTANCE`, `--pipe`/`HARBOR_IPC_PIPE`, `--quit-server`, bidirectional sibling propagation, diagnostics probe alignment, isolated `tab-groups.json`, distinct tray tooltip, and unit tests.
- **Dev launcher (`scripts/dev/run_harbor.ps1` & `scripts/tests/test_run_harbor.ps1`):** Canonical repo-root + profile dev instance ID (compatible with `huacnlee/cargo`), pre-build graceful server stop (unless `-KeepServer`), `-BuildOnly` preservation, and offline regression tests.
- **Verification scripts, E2E tests & docs (`scripts/terminal/`, `tests/client_server_e2e.rs`, `scripts/README.md`, `docs/developer/testing.md`):** Isolated script launches with sibling `harbor-server.exe` and exit cleanup, headless `HARBOR_SERVER_NO_TRAY=1`, E2E isolation coverage, updated developer docs, and repo quality gates.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | `run_harbor.ps1` relies on the `--instance`/`HARBOR_INSTANCE` and `--quit-server` contracts implemented in `harbor`/`harbor-server` |
| T0001 | T0003 | E2E isolation tests and verification scripts rely on the delivered instance isolation, isolated `tab-groups.json`, and `--quit-server` support |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0002, T0003 | Shared documentation (`scripts/README.md`, `docs/developer/testing.md`) if both update usage guides | Keep `T0002` focused on `scripts/dev/run_harbor.ps1` and `scripts/tests/test_run_harbor.ps1`; update `scripts/README.md` and `docs/developer/testing.md` once in `T0003` (or coordinate edits sequentially). |

## Recommended Order

1. `T0001` — `harbor-ipc` endpoint isolation, `harbor`/`harbor-server` CLI/env flags, bidirectional sibling propagation, isolated `tab-groups.json`, distinct tray tooltip, and unit tests.
2. `T0002` — `scripts/dev/run_harbor.ps1` auto-isolation, pre-build graceful stop, `-KeepServer`, and offline tests (can run in parallel with `T0003` after `T0001`).
3. `T0003` — Verification script hygiene, `tests/client_server_e2e.rs` isolation coverage, developer docs, and full local quality gates.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-ipc-and-binary-dev-instance-isolation.md](./T0001-ipc-and-binary-dev-instance-isolation.md) | Deterministic `pipe > instance > portable > debug-dev > installed` endpoint resolution, CLI/env flags, `--quit-server`, bidirectional sibling propagation, isolated `tab-groups.json`, and distinct tray tooltip |
| T0002 | [T0002-dev-launcher-auto-isolation-and-graceful-server-restart.md](./T0002-dev-launcher-auto-isolation-and-graceful-server-restart.md) | `scripts/dev/run_harbor.ps1` derives repo+profile dev instance, gracefully stops stale matching server before rebuild (unless `-KeepServer`), preserves `-BuildOnly` and `huacnlee/cargo` compatibility |
| T0003 | [T0003-verification-scripts-and-e2e-isolation-hygiene.md](./T0003-verification-scripts-and-e2e-isolation-hygiene.md) | Isolated verification scripts with sibling `harbor-server.exe` and exit cleanup, `client_server_e2e.rs` isolation coverage, updated docs, and passing quality gates |
