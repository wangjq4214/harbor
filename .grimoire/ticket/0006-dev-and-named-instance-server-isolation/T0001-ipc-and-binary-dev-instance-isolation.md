# IPC and Binary Dev/Named-Instance Isolation

**Ticket ID:** T0001
**Source:** [Spec 0074](../../spec/0074-dev-and-named-instance-server-isolation.md), [ADR 0131](../../adr/0131-dev-and-named-instance-server-isolation.md)
**Status:** Done

## Goal

Give `harbor.exe` and `harbor-server.exe` deterministic instance isolation so debug builds and explicitly named instances never collide with Installed release Harbor or each other, support targeted graceful shutdown (`--quit-server`), propagate identity bidirectionally across sibling spawns, isolate persisted `tab-groups.json` from `~/.harbor/tab-groups.json` while keeping `~/.harbor/config.toml` shared, and distinguish dev/named tray tooltips.

## Affected Surfaces

- `crates/harbor-ipc/src/endpoint.rs` and `crates/harbor-ipc/src/endpoint/tests.rs`
- `crates/harbor-config/src/paths.rs` (if adding an instance-scoped `tab-groups.json` path helper)
- `crates/harbor-server/src/{main.rs,runtime.rs,tray.rs,workspace.rs}` and relevant unit tests
- `src/{main.rs,ipc_client.rs,diagnostics/bundle.rs}` and relevant unit tests

## Approach

- Extend `harbor-ipc::endpoint` with `INSTANCE_ENV_VAR` (`HARBOR_INSTANCE`), `InstallMode` / endpoint metadata representing `Installed`, `Portable`, and isolated dev/named instances (carrying a stable sanitized instance key and display label), and a pure resolver taking `(executable, user_identity, is_debug, instance_override, pipe_override)` enforcing:
  1. `pipe_override` (`--pipe` / `HARBOR_IPC_PIPE`)
  2. `instance_override` (`--instance` / `HARBOR_INSTANCE`)
  3. `Portable` (`harbor.portable` beside executable — takes precedence over debug auto-isolation)
  4. `debug-dev` (`is_debug` when non-portable: user + canonical executable directory hash)
  5. `Installed` (unchanged release per-user single-instance pipe)
- Keep existing unit tests deterministic regardless of `cfg!(debug_assertions)` by passing explicit `is_debug` in pure resolver tests while keeping runtime callers using `cfg!(debug_assertions)`.
- Parse `--instance <name>` / `--pipe <name>` (with CLI taking precedence over env vars) in both `harbor-server` and `harbor` (`src/diagnostics/bundle.rs` `parse_cli_args`), and add `--quit-server` on `harbor.exe` to send `ConnectMode::RequestQuit` to the resolved endpoint without opening a window or spawning a server (exiting cleanly when no server is listening).
- Align `src/diagnostics/bundle.rs` server status probing with the parsed endpoint override so `--diagnostics` probes the matching instance.
- Propagate resolved `--pipe` / `--instance` (or env vars) bidirectionally in `src/ipc_client.rs` (client → `harbor-server.exe`) and `crates/harbor-server/src/runtime.rs` (`spawn_sibling_frontend`, server tray → `harbor.exe`).
- Keep reading/watching `~/.harbor/config.toml` for non-portable dev/named instances, while routing `group_state_path` in `ServerWorkspace` to `~/.harbor/instances/<instance-key>/tab-groups.json` (provisional path from Spec 0074) so `~/.harbor/tab-groups.json` is never polluted.
- Update `crates/harbor-server/src/tray.rs` to show distinct tooltip text for dev/named instances (distinct from `"Harbor"` and `"Harbor (Portable)"`).

## Dependencies and Coordination

- **Blocked by:** none
- **Blocks:** T0002 (needs `--instance`/`HARBOR_INSTANCE` and `--quit-server`), T0003 (needs delivered isolation and targeted quit contract for E2E tests and scripts)
- **Coordination risks:** Avoid breaking existing `tests/client_server_e2e.rs` and `tests/diagnostics_resilience.rs` assertions that run debug binaries in temp portable directories and expect `InstallMode::Portable` / `"portable": true`.

## Acceptance

- [ ] Pure endpoint resolver unit tests verify strict precedence: `pipe > instance > portable > debug-dev > installed`, canonical directory normalization, distinct users/worktrees/instances, and deterministic case-insensitive user hashing.
- [ ] Running a debug non-portable `harbor.exe` / `harbor-server.exe` resolves a directory-scoped pipe distinct from release Installed Harbor and from another directory's debug build, while a debug binary beside `harbor.portable` still resolves `InstallMode::Portable` and reports `"portable": true` in diagnostics.
- [ ] Both `harbor.exe` and `harbor-server.exe` accept `--instance` / `HARBOR_INSTANCE` and `--pipe` / `HARBOR_IPC_PIPE` (CLI overriding env), and propagate identity bidirectionally when spawning siblings.
- [ ] `harbor.exe --quit-server` (with optional `--instance` / `--pipe`) sends `ConnectMode::RequestQuit` only to the matching endpoint, waits or exits cleanly if unreachable, and never spawns a new server or touches another instance.
- [ ] Non-portable dev and named instances continue loading/watching `~/.harbor/config.toml` while persisting `tab-groups.json` under an isolated per-instance path without mutating `~/.harbor/tab-groups.json`.
- [ ] System tray tooltip distinguishes dev/named instances from `"Harbor"` and `"Harbor (Portable)"`.
- [ ] Targeted unit tests pass for `harbor-ipc`, `harbor-config`, `harbor-server`, and `harbor`.

## Out of Scope

- Changing `harbor-ipc` wire protocol version.
- Modifying release non-portable Installed single-instance behavior or installer packaging.
- Redirecting or blocking explicit `Quick Save` writes to shared `~/.harbor/config.toml`.
- Updating `scripts/dev/run_harbor.ps1` (T0002) or `scripts/terminal/*` verification scripts (T0003).
