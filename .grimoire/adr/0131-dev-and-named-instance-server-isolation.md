# Dev and Named-Instance Server Isolation

**Status:** Active
**Date:** 2026-12-22
**Applies to:** `crates/harbor-ipc/src/endpoint.rs`, `crates/harbor-server/src/tray.rs`, `scripts/dev/run_harbor.ps1`
**Enforced by:** `crates/harbor-ipc/src/endpoint/tests.rs`, `crates/harbor-server/src/tray/tests.rs`, `scripts/tests/test_run_harbor.ps1`
**Revisit when:** Endpoint precedence changes or dev/named instances stop sharing ~/.harbor/config.toml.
**Extends:** [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md)

## Context

Under [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), non-portable `harbor.exe` and `harbor-server.exe` resolve a single per-user Windows Named Pipe (`\\.\pipe\harbor-server-v{ver}-{user_hash}`) and keep `harbor-server.exe` resident in the system tray after window close. During local development and testing, this causes four recurring startup conflicts:

1. Launching a development build (`scripts/dev/run_harbor.ps1`, `cargo run`, or `target/debug/harbor.exe`) while a daily-driver installed Harbor is running collides on the same pipe, focusing the installed window or failing with `VersionMismatch`.
2. Closing a dev window leaves the old dev `harbor-server.exe` resident, locking `harbor-server.exe` during rebuilds or causing the next dev launch to attach to stale server code.
3. Running multiple git branches/worktrees or local `debug` and `release` builds concurrently collides on the same non-portable pipe.
4. Automated tests (`cargo test`) and local verification scripts (`scripts/terminal/observe_panes_windows.ps1`, `scripts/terminal/verify_osc52_windows.ps1`, etc.) risk colliding with an existing server or leaving orphaned background servers running.

Additionally, non-portable instances share `~/.harbor/tab-groups.json` and identical tray tooltips (`"Harbor"`), making it easy for dev/test sessions to pollute daily tab groups or be confused with the installed tray icon.

## Decision

1. **Deterministic Endpoint Precedence (preserving Release Installed single-instance behavior):**
   Resolve `harbor-ipc` endpoints in strict order:
   1. Explicit raw pipe override (`--pipe <name>` / `HARBOR_IPC_PIPE`) — highest priority for existing tests and scripts.
   2. Explicit named instance (`--instance <name>` / `HARBOR_INSTANCE`) — enables isolated local `release` testing (`run_harbor.ps1 -Release`), parallel named instances, and verification scripts.
   3. `Portable Distribution Mode` (`harbor.portable` beside the executable per [ADR 0057](./0057-windows-installation-and-portable-isolation.md)) — takes precedence over debug auto-isolation so debug binaries copied into portable test directories retain `InstallMode::Portable` and `"portable": true` in status/diagnostics.
   4. Debug build auto-isolation (`cfg!(debug_assertions)` when non-portable and no explicit override) — automatically scopes the Named Pipe by user identity plus canonical executable directory hash, isolating `cargo run` / `target/debug/harbor.exe` from installed Harbor and across worktrees.
   5. Release non-portable default — unchanged per-user single-instance `Installed` endpoint (`\\.\pipe\harbor-server-v{ver}-{user_hash}`).
2. **Resident Lifecycle with Targeted Pre-Build Restart:**
   Keep resident system-tray and detach/reattach behavior in dev/named instances so those flows remain testable. Update `scripts/dev/run_harbor.ps1` to gracefully stop any existing server bound to that launcher's exact derived dev instance (via `ConnectMode::RequestQuit` and waiting for exit/pipe release) before rebuilding and launching, never affecting installed daily Harbor or unrelated instances.
3. **Shared Config, Isolated Group State, Distinct Tray Labeling:**
   Dev and named instances continue reading and watching `~/.harbor/config.toml` so daily themes, fonts, and keybindings apply immediately. Persisted `tab-groups.json` state is isolated from `~/.harbor/tab-groups.json` so dev/test group edits never pollute daily tab groups. The system tray tooltip distinguishes dev/named instances (e.g., `Harbor (Dev)` or instance-labeled) from `"Harbor"` and `"Harbor (Portable)"`.
4. **Verification Script and Test Hygiene:**
   Local verification scripts and E2E tests launch isolated instances (or portable directories with sibling `harbor-server.exe`), disable the tray icon when headless (`HARBOR_SERVER_NO_TRAY=1`), and gracefully shut down any spawned server on exit.

## Alternatives Rejected

- **Script-only isolation without debug auto-isolation:** Running `cargo run` or `target/debug/harbor.exe` directly would still collide with the daily installed Harbor instance.
- **Non-resident dev server exiting on window close:** Would diverge from production lifecycle semantics and prevent testing tray residency, detach, and reattach during normal development.
- **Full portable-like config sandbox for dev instances:** Would cut dev sessions off from the developer's `~/.harbor/config.toml` settings (theme, fonts, keybindings, profiles) and require duplicating configuration manually.

## Consequences

- Installed release Harbor keeps its exact per-user single-instance and tray behavior.
- Debug builds, parallel worktrees, `run_harbor.ps1 -Release` dev runs, and verification scripts coexist with daily Harbor and each other without pipe collisions, exe lock failures, or `tab-groups.json` pollution.
- Because `~/.harbor/config.toml` remains shared in dev/named instances, config reloads apply immediately and explicit `Quick Save` writes still target `~/.harbor/config.toml`.
- `harbor.exe` and `harbor-server.exe` must propagate instance/pipe identity bidirectionally when auto-spawning siblings so tray-launched frontends attach to the same server instance.
