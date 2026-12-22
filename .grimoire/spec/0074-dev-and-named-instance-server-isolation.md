# Dev and Named-Instance Server Isolation

**Spec ID:** 0074
**Status:** Implemented
**Date:** 2026-12-22
**Sources:** `grimoire-refine` conversation handoff (2026-12-22), [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md); affected surfaces: `crates/harbor-ipc/src/endpoint.rs`, `crates/harbor-server/src/{main.rs,runtime.rs,tray.rs,workspace.rs}`, `src/{main.rs,ipc_client.rs,diagnostics/bundle.rs}`, `scripts/dev/run_harbor.ps1`, `scripts/terminal/{observe_panes_windows.ps1,verify_osc52_windows.ps1}`, `tests/client_server_e2e.rs`

## Requirements

- **Conflict-free parallel execution across all four dev/test scenarios:**
  1. Running a dev build (`scripts/dev/run_harbor.ps1`, `cargo run`, or `target/debug/harbor.exe`) while a daily-driver installed Harbor is running never focuses the installed window, collides on its pipe, or triggers `VersionMismatch`.
  2. Closing a dev window leaves resident detach/reattach testable while rebuilding/relaunching via `scripts/dev/run_harbor.ps1` gracefully stops only that dev instance's old server first so `harbor-server.exe` is not locked and the new client attaches to freshly built server code.
  3. Multiple git branches/worktrees and local `debug` vs `release` dev builds run concurrently without colliding with each other or with installed Harbor.
  4. Automated tests (`cargo test`) and local verification scripts run against isolated instances (or portable directories with sibling `harbor-server.exe`), suppress the tray when headless, and leave zero orphaned servers after exit.
- **Deterministic endpoint resolution precedence (`harbor-ipc`):**
  1. Explicit raw pipe override (`--pipe <name>` / `HARBOR_IPC_PIPE`) — highest priority, preserving compatibility with existing E2E tests and scripts.
  2. Explicit named instance (`--instance <name>` / `HARBOR_INSTANCE`) — derives a user-scoped, instance-isolated Named Pipe for `run_harbor.ps1 -Release`, parallel local runs, and verification scripts.
  3. `Portable Distribution Mode` (`harbor.portable` beside executable) — takes precedence over debug auto-isolation so debug binaries copied into portable test directories retain `InstallMode::Portable` and `"portable": true` in status/diagnostics.
  4. Debug build auto-isolation (`cfg!(debug_assertions)` when non-portable and no explicit override) — automatically scopes the Named Pipe by user identity plus canonical executable directory hash so `cargo run` / `target/debug/harbor.exe` never collides with installed Harbor or other worktrees.
  5. Release non-portable default — unchanged per-user single-instance `Installed` endpoint (`\\.\pipe\harbor-server-v{ver}-{user_hash}`).
- **CLI, environment, propagation, and diagnostics contract (`harbor`, `harbor-server`):**
  - Both binaries accept `--instance <name>` / `HARBOR_INSTANCE` and `--pipe <name>` / `HARBOR_IPC_PIPE` (with CLI flag overriding env var when both are provided).
  - Support an explicit headless quit control (`--quit-server` on `harbor.exe` or equivalent targeted `ConnectMode::RequestQuit` command) targeting only the resolved endpoint so launchers and scripts can gracefully shut down a specific instance without touching others.
  - Propagate resolved instance/pipe overrides bidirectionally when auto-spawning siblings: client → `harbor-server.exe` (`src/ipc_client.rs`) and server tray → `harbor.exe` (`crates/harbor-server/src/runtime.rs`).
  - `harbor.exe --diagnostics` (`src/diagnostics/bundle.rs`) resolves the same endpoint (honoring `--instance`/`HARBOR_INSTANCE` and `--pipe`/`HARBOR_IPC_PIPE`) when probing live server status.
- **Shared config, isolated tab-group persistence, and distinct tray tooltip:**
  - Non-portable dev and named instances continue reading and watching `~/.harbor/config.toml` so daily themes, fonts, and keybindings apply live.
  - Non-portable dev and named instances isolate persisted `tab-groups.json` writes from `~/.harbor/tab-groups.json` so dev/test group edits never pollute daily tab groups.
  - `System Tray Host` displays a distinct tooltip for dev/named instances (e.g., `Harbor (Dev)` or instance-labeled) distinct from `"Harbor"` (Installed release) and `"Harbor (Portable)"`.
- **Dev launcher contract (`scripts/dev/run_harbor.ps1`):**
  - Derives a deterministic dev instance ID from canonical repository root + build profile (`debug`/`release`) without inferring `target/debug` or `target/release` paths, preserving `huacnlee/cargo` shared build cache compatibility.
  - Before `cargo build` and launch, gracefully stops only the server bound to that derived dev instance (via `RequestQuit` and waiting for process/pipe release), unless `-KeepServer` is passed.
  - Passes the derived instance to the launched `harbor.exe`.
  - Preserves `-BuildOnly` output contract (emitting only Cargo's reported executable path and staging ConPTY without launching).
- **Verification script and E2E hygiene:**
  - `scripts/terminal/observe_panes_windows.ps1` stages sibling `harbor-server.exe` alongside `harbor.exe`, sets `HARBOR_SERVER_NO_TRAY=1`, and gracefully shuts down the portable server on exit/failure.
  - `scripts/terminal/verify_osc52_windows.ps1` (and sibling `scripts/terminal/verify_*_windows.ps1` launchers that spawn `harbor.exe`) use isolated instances and clean up spawned servers on exit.

## Solution

Extend `harbor-ipc::endpoint` with explicit instance/debug-dev isolation modes and a pure, deterministic resolver API (so unit tests stay independent of `cfg!(debug_assertions)`), wire `--instance`/`HARBOR_INSTANCE`, `--pipe`/`HARBOR_IPC_PIPE`, and `--quit-server` symmetrically through `harbor` and `harbor-server`, isolate `tab-groups.json` persistence and tray tooltip labeling for non-portable dev/named instances while keeping `~/.harbor/config.toml` shared, and update `scripts/dev/run_harbor.ps1` and verification scripts to manage isolated server lifetimes cleanly.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Endpoint resolution (`harbor-ipc`) | `crates/harbor-ipc/src/endpoint.rs` → `harbor`, `harbor-server`, `diagnostics` | Executable path, user identity, `is_debug` flag, optional `instance` and raw `pipe` overrides | Deterministic `PipeEndpoint` (`pipe_name`, `mode`, optional instance key/label) enforcing `pipe > instance > portable > debug-dev > installed` |
| Client/Server CLI & lifecycle (`harbor`, `harbor-server`) | `src/{main.rs,ipc_client.rs,diagnostics/bundle.rs}`, `crates/harbor-server/src/{main.rs,runtime.rs}` | `--instance`/`HARBOR_INSTANCE`, `--pipe`/`HARBOR_IPC_PIPE`, `--quit-server` | Consistent endpoint resolution, bidirectional sibling propagation, diagnostics probe alignment, and targeted `ConnectMode::RequestQuit` exit |
| Server state & tray presentation (`harbor-server`, `harbor-config`) | `crates/harbor-server/src/{runtime.rs,workspace.rs,tray.rs}`, `crates/harbor-config/src/paths.rs` | Resolved endpoint mode/instance key and `config_path` | Shared `~/.harbor/config.toml`, isolated `tab-groups.json` for dev/named instances (never touching `~/.harbor/tab-groups.json`), distinct tray tooltip |
| Dev launcher (`scripts/dev/run_harbor.ps1`) | `scripts/dev/run_harbor.ps1` → Cargo & `harbor.exe` | Canonical `$repoRoot`, `-Release`, `-KeepServer`, `-BuildOnly`, `-CargoPath` | Deterministic repo+profile instance ID (compatible with `huacnlee/cargo`), pre-build graceful stop of matching dev server, intact `-BuildOnly` output |
| Verification scripts & E2E tests | `scripts/terminal/*`, `tests/client_server_e2e.rs` | Built `harbor.exe` + sibling `harbor-server.exe` | Isolated test/script endpoints, headless `HARBOR_SERVER_NO_TRAY=1`, guaranteed server shutdown on exit/failure |

## End-to-End Tests

### Installed release Harbor and debug/dev Harbor coexist without conflict
- **Given:** An Installed release Harbor server is running with its default per-user pipe and `"Harbor"` tray icon.
- **When:** A debug/dev `harbor.exe` is launched directly (`cargo run` / `target/debug/harbor.exe`).
- **Then:** The dev client resolves a distinct directory-scoped pipe, auto-spawns its own sibling `harbor-server.exe`, opens its own window without focusing the installed window or hitting `VersionMismatch`, and displays a distinct dev tray tooltip.

### Parallel worktrees and debug vs `-Release` builds stay isolated
- **Given:** Two repository checkouts/worktrees (or one repo running both `run_harbor.ps1` and `run_harbor.ps1 -Release`).
- **When:** Both are started concurrently.
- **Then:** Each checkout/profile resolves a distinct endpoint, runs an independent `harbor-server.exe`, and neither focuses nor terminates the other.

### `run_harbor.ps1` restarts only the matching stale dev server before rebuild
- **Given:** A daily Installed Harbor and a dev server launched via `run_harbor.ps1` are both running (dev window closed, dev server still resident).
- **When:** `run_harbor.ps1` runs again without `-KeepServer`.
- **Then:** Only the matching dev server receives `RequestQuit` and exits before `cargo build` (avoiding exe file locks); the newly built client attaches to a newly started server; the daily Installed Harbor stays untouched. When `-KeepServer` is passed, the existing dev server is kept running and reattached.

### Isolated `tab-groups.json` with live shared `~/.harbor/config.toml`
- **Given:** `~/.harbor/tab-groups.json` contains daily-driver persisted groups and `~/.harbor/config.toml` is configured.
- **When:** A dev or named instance creates/edits persistent tab groups and `~/.harbor/config.toml` is modified.
- **Then:** The dev/named instance writes its group state to its isolated instance path leaving `~/.harbor/tab-groups.json` byte-for-byte unchanged, while config reload picks up `~/.harbor/config.toml` updates.

### Portable mode takes precedence over debug auto-isolation
- **Given:** A debug `harbor.exe` and `harbor-server.exe` copied into a directory containing `harbor.portable`.
- **When:** The server starts and `harbor.exe --diagnostics` probes status.
- **Then:** Both resolve `InstallMode::Portable` (not debug-dev), `summary.json` reports `"portable": true`, and portable `config.toml` / `tab-groups.json` remain beside the executable.

### Verification scripts run isolated and leave zero orphaned servers
- **Given:** An Installed Harbor server is already running.
- **When:** `scripts/terminal/observe_panes_windows.ps1` (or an updated `verify_*_windows.ps1` launcher) completes or fails mid-run.
- **Then:** The script uses an isolated instance/portable dir with sibling `harbor-server.exe`, leaves the existing Installed Harbor untouched, and cleanly terminates its spawned server process before returning.

## Decisions

- **Choice:** Endpoint precedence `pipe > instance > portable > debug-dev > installed`.
  - **Reason/source:** Confirmed during `grimoire-refine` / [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md); preserves [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md) release single-instance behavior and keeps existing debug-built portable E2E/diagnostics tests (`tests/client_server_e2e.rs`, `tests/diagnostics_resilience.rs`) passing.
- **Choice:** Retain resident tray/reattach behavior in dev builds and have `scripts/dev/run_harbor.ps1` gracefully stop the matching dev server via `RequestQuit` before rebuild/launch.
  - **Reason/source:** Confirmed during `grimoire-refine` / [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md); avoids exe locks and stale-server attaches without sacrificing dev testability of tray/reattach flows.
- **Choice:** Share `~/.harbor/config.toml`, isolate `tab-groups.json`, and label the tray tooltip distinctly for dev/named instances.
  - **Reason/source:** Confirmed during `grimoire-refine` / [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md); extends [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md).
- **Provisional assumptions (low-risk, reversible):**
  - Isolated non-portable `tab-groups.json` lives at `~/.harbor/instances/<instance-key>/tab-groups.json` so it never touches `~/.harbor/tab-groups.json` and survives `cargo clean`.
  - Because `~/.harbor/config.toml` is intentionally shared, invoking `Quick Save` (`Session Profile Save`) in a dev/named instance writes to `~/.harbor/config.toml`.
  - `scripts/dev/run_harbor.ps1` derives its deterministic instance ID from canonical repository root + build profile (`debug`/`release`) to stay compatible with `huacnlee/cargo` shared build caches (outside `target/`), and provides `-KeepServer` for manual reattach/focus testing without restarting the dev server.

## Test Plan

- **Unit tests (`harbor-ipc`, `harbor-config`, `harbor-server`, `harbor`):** Endpoint precedence matrix (`pipe > instance > portable > debug-dev > installed`), canonical directory normalization, distinct users/worktrees/instances, CLI/env parsing and precedence (`--instance`/`HARBOR_INSTANCE`, `--pipe`/`HARBOR_IPC_PIPE`, `--quit-server`), isolated `tab-groups.json` path derivation, and tray tooltip formatting.
- **E2E tests (`tests/client_server_e2e.rs`):** Concurrent named/dev instance isolation, `tab-groups.json` non-pollution against a seeded parent state file, sibling propagation across client↔server, `--quit-server` clean exit of only the targeted instance, and portable-over-debug precedence.
- **Launcher regression tests (`scripts/tests/test_run_harbor.ps1`):** Offline tests verifying canonical repo+profile instance derivation (never assuming `target/debug` or `target/release`), pre-build graceful stop invocation, `-KeepServer` skipping stop, `-BuildOnly` output contract, and instance propagation on launch.
- **Fast repo gate:** `pwsh -NoProfile -File scripts/dev/check_quick.ps1`.

## Out of Scope

- Changing `harbor-ipc` wire protocol version (`ConnectMode::RequestQuit` already exists).
- Changing release non-portable per-user single-instance behavior or MSI/ZIP installer payload layout.
- Blocking or redirecting `Quick Save` when `~/.harbor/config.toml` is intentionally shared.
- Multi-window-per-server support.
