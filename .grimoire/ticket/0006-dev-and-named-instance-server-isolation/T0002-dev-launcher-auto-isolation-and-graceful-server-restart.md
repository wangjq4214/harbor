# Dev Launcher Auto-Isolation and Graceful Server Restart

**Ticket ID:** T0002
**Source:** [Spec 0074](../../spec/0074-dev-and-named-instance-server-isolation.md), [ADR 0131](../../adr/0131-dev-and-named-instance-server-isolation.md)
**Status:** Done

## Goal

Update `scripts/dev/run_harbor.ps1` so every dev run (both debug and `-Release`) automatically targets a deterministic instance derived from canonical repo root + build profile, gracefully stops any stale server on that exact instance before `cargo build` (unless `-KeepServer` is passed), passes the instance through on launch, and preserves `-BuildOnly` and `huacnlee/cargo` shared-cache compatibility.

## Affected Surfaces

- `scripts/dev/run_harbor.ps1`
- `scripts/tests/test_run_harbor.ps1`

## Approach

- Compute a deterministic dev instance ID from canonicalized `$repoRoot` and profile (`debug` vs `release`) without assuming `target/debug` or `target/release` exists (preserving `huacnlee/cargo` shared-cache compatibility tested by `test_run_harbor.ps1`).
- Add `[switch]$KeepServer` parameter to `scripts/dev/run_harbor.ps1`.
- When not `-KeepServer` and not `-BuildOnly` (or before rebuilding when an existing dev server would lock `harbor-server.exe`), send a targeted graceful shutdown (`ConnectMode::RequestQuit` directly over the matching instance pipe or via the existing/built `harbor.exe --quit-server --instance <id>`) and wait briefly for exit/pipe release so Cargo can overwrite `harbor-server.exe` without locking and the next launch runs freshly built server code.
- Pass `--instance <id>` (or `HARBOR_INSTANCE`) when launching the built `harbor.exe`, while leaving any caller-supplied `-AppArgs` intact.
- Keep `-BuildOnly` emitting only Cargo's reported executable path and staging ConPTY without launching Harbor.
- Extend offline regression tests in `scripts/tests/test_run_harbor.ps1` (preserving fake Cargo and launch-guard discipline) to verify:
  - Deterministic instance derivation differs between `debug` and `-Release` and across repo paths.
  - Pre-build graceful stop runs only for the matching dev instance and is skipped when `-KeepServer` is set.
  - `-BuildOnly` continues returning only the exact Cargo-reported executable path without inferring `target/`.

## Dependencies and Coordination

- **Blocked by:** T0001 (requires `--instance`/`HARBOR_INSTANCE` and `--quit-server` contract from `harbor`/`harbor-server`)
- **Blocks:** none
- **Coordination risks:** Can run in parallel with T0003 after T0001. Leave `scripts/README.md` and `docs/developer/testing.md` edits to T0003 to avoid merge conflicts.

## Acceptance

- [ ] `scripts/dev/run_harbor.ps1` derives a deterministic instance ID from canonical `$repoRoot` + profile (`debug`/`release`) without assuming `target/debug` or `target/release`.
- [ ] Running `scripts/dev/run_harbor.ps1` against a stale resident dev server gracefully stops only that matching dev server before rebuilding and attaches the new client to the newly built server; daily Installed Harbor and other worktree/profile instances remain untouched.
- [ ] Passing `-KeepServer` skips stopping the matching dev server so developers can test reattach/focus flows.
- [ ] `scripts/dev/run_harbor.ps1 -Release` runs under its own isolated release-dev instance (distinct from both Installed release Harbor and debug dev Harbor).
- [ ] `scripts/dev/run_harbor.ps1 -BuildOnly` still outputs only Cargo's reported executable path and stages ConPTY without launching.
- [ ] `pwsh -NoProfile -File scripts/tests/test_run_harbor.ps1` passes with new regression assertions.

## Out of Scope

- Changing `harbor-ipc` / `harbor-server` / `harbor` Rust code (T0001).
- Modifying `scripts/terminal/*` verification scripts or `docs/developer/testing.md` (T0003).
- Force-killing unrelated `harbor-server.exe` processes by image name.
