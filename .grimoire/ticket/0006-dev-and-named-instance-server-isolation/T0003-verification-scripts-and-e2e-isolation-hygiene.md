# Verification Scripts, E2E Isolation Coverage, and Docs Hygiene

**Ticket ID:** T0003
**Source:** [Spec 0074](../../spec/0074-dev-and-named-instance-server-isolation.md), [ADR 0131](../../adr/0131-dev-and-named-instance-server-isolation.md)
**Status:** Done

## Goal

Eliminate server startup collisions and orphaned daemon leaks in local verification scripts, add end-to-end coverage in `tests/client_server_e2e.rs` for dev/named-instance isolation and targeted quit, update developer documentation, and verify all repo quality gates.

## Affected Surfaces

- `scripts/terminal/observe_panes_windows.ps1`
- `scripts/terminal/verify_osc52_windows.ps1` (plus audit of sibling `scripts/terminal/verify_*_windows.ps1` launchers that spawn `harbor.exe`)
- `tests/client_server_e2e.rs`
- `scripts/README.md`, `docs/developer/testing.md`

## Approach

- In `scripts/terminal/observe_panes_windows.ps1`:
  - Stage sibling `harbor-server.exe` beside the copied portable `harbor.exe` (currently only `harbor.exe` is copied).
  - Set `HARBOR_SERVER_NO_TRAY=1` for the headless run.
  - Ensure the `finally` block gracefully quits the spawned portable server (`harbor.exe --quit-server` or matching pipe `RequestQuit`) and verifies it exited without touching any Installed Harbor server.
- In `scripts/terminal/verify_osc52_windows.ps1` (and any sibling `scripts/terminal/verify_*_windows.ps1` that directly launches `harbor.exe`):
  - Launch under a unique isolated instance (`HARBOR_INSTANCE` / `--instance`) with `HARBOR_SERVER_NO_TRAY=1`.
  - Gracefully shut down the spawned instance's server on exit/failure.
- In `tests/client_server_e2e.rs`, add E2E tests covering:
  - Two distinct named instances (and/or non-portable debug-dev vs named instance) running concurrently with distinct PIDs and isolated terminals.
  - `harbor.exe --quit-server --instance <id>` cleanly terminating only the targeted instance while leaving another instance alive.
  - Persistent tab groups created in an isolated named instance leaving a seeded `~/.harbor/tab-groups.json` (or parent state file) untouched.
  - Bidirectional propagation: client launched with `--instance` spawns matching server; server tray helper preserves instance override when spawning sibling frontend (if unit-tested in T0001, reference/verify integration here).
  - Existing debug-built portable E2E tests and `tests/diagnostics_resilience.rs` continue passing unchanged.
- Update `scripts/README.md` and `docs/developer/testing.md` to document `run_harbor.ps1` auto-isolation, `-KeepServer`, `--instance` / `--quit-server`, and script cleanup guarantees.
- Run local verification gates (`pwsh -NoProfile -File scripts/dev/check_quick.ps1`, relevant `cargo test` targets, and `scripts/tests/test_run_harbor.ps1` after T0002 lands).

## Dependencies and Coordination

- **Blocked by:** T0001 (requires `--instance`/`HARBOR_INSTANCE`, isolated `tab-groups.json`, and `--quit-server` contract)
- **Blocks:** none
- **Coordination risks:** Can run in parallel with T0002 after T0001; `T0003` owns updates to `scripts/README.md` and `docs/developer/testing.md`.

## Acceptance

- [ ] `scripts/terminal/observe_panes_windows.ps1` copies sibling `harbor-server.exe` into its portable test directory, sets `HARBOR_SERVER_NO_TRAY=1`, and gracefully stops its spawned portable server in `finally`.
- [ ] `scripts/terminal/verify_osc52_windows.ps1` (and any audited sibling `verify_*_windows.ps1` launchers spawning `harbor.exe`) uses an isolated instance with `HARBOR_SERVER_NO_TRAY=1` and shuts down its spawned server on exit/failure.
- [ ] `tests/client_server_e2e.rs` verifies concurrent isolated instances, targeted `--quit-server` shutdown, `tab-groups.json` non-pollution, and preserved portable-over-debug precedence.
- [ ] `scripts/README.md` and `docs/developer/testing.md` accurately describe dev/named-instance isolation, `-KeepServer`, and `--quit-server`.
- [ ] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` and targeted `cargo test --test client_server_e2e --test diagnostics_resilience` pass.

## Out of Scope

- Changing `harbor-ipc` / `harbor-server` / `harbor` production code (T0001).
- Changing `scripts/dev/run_harbor.ps1` (T0002).
- Modifying unrelated non-Windows or pure-Python verification scripts that do not spawn `harbor.exe`.
