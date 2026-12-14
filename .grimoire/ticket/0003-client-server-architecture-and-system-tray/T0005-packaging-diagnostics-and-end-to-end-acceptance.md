# Dual-Binary Packaging, Combined Diagnostics, and End-to-End Acceptance

**Ticket ID:** T0005
**Source:** [Spec 0061](../../spec/0061-client-server-architecture-and-system-tray.md); [ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md); [ADR 0057](../../adr/0057-windows-installation-and-portable-isolation.md); [ADR 0113](../../adr/0113-diagnostics-crash-reporting-and-release-readiness.md)
**Status:** Done

## Goal

Update Windows packaging (MSI installer, Portable ZIP, and `justfile` workflows), extend bounded logging and `harbor --diagnostics` to cover both `harbor.exe` and `harbor-server.exe`, and verify all Spec 0061 end-to-end scenarios.

## Affected Surfaces

- `installer/windows/` (WiX / MSI manifests and Portable ZIP packaging scripts)
- `justfile` and build/test helper scripts
- `src/diagnostics.rs` and `src/diagnostics/bundle.rs` (plus `harbor-server` logging/crash hook integration)
- Integration / E2E acceptance test suite (`tests/` or `src/` integration tests)

## Approach

- Include `harbor-server.exe` alongside `harbor.exe` and the executable-relative ConPTY runtime assets in both MSI installation layouts (per-user and per-machine) and Portable ZIP archives (`harbor.portable`).
- Configure `harbor-server.exe` with bounded rolling log rotation and crash record retention (`harbor-server.log` / `crash-server-*.log` or unified log directory following `ADR 0113` rules: debug cwd, release `~/.harbor/`, excluded from `harbor.portable` redirection, with test/non-interactive fatal dialog suppression).
- Extend `harbor --diagnostics` and Command Palette `Export Diagnostics` to record server liveness/pipe mode summary and bounded log/crash tails from both client and server while keeping terminal contents, clipboard data, and secrets excluded by default.
- Implement automated Windows E2E acceptance tests covering cold launch, detach-on-close + reattach persistence, last-tab detach + reopen default tab, duplicate launch focus handoff, Installed vs. Portable isolation, Quit Harbor cleanup, and unexpected server termination disconnect UX.

## Dependencies and Coordination

- **Blocked by:** T0003 (requires server system tray host); T0004 (requires migrated frontend client).
- **Blocks:** None.
- **Coordination risks:** Avoid breaking existing MSI upgrade/uninstall and `harbor.portable` isolation contracts (`ADR 0057`) or leaking sensitive fields in diagnostic bundles (`ADR 0113`).

## Acceptance

- [x] Both MSI and Portable ZIP build outputs contain `harbor.exe`, `harbor-server.exe`, and required ConPTY runtime files; `justfile` dev/run/package recipes work with both binaries.
- [x] `harbor-server.exe` writes bounded logs and redacted crash records, and `harbor --diagnostics` includes both client and server summary/log tails without terminal contents or secrets.
- [x] All 7 End-to-End Test scenarios in [Spec 0061](../../spec/0061-client-server-architecture-and-system-tray.md) pass on Windows.

## Out of Scope

- Code signing, GitHub Release publication, or non-Windows packaging.
- Cross-version mixed client/server upgrades beyond cleanly replacing both binaries together during MSI/ZIP updates.
