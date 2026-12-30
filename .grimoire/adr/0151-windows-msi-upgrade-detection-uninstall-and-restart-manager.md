# Windows MSI Upgrade Detection, Uninstall Discoverability, and Restart Manager Shutdown

**Status:** Active
**Date:** 2026-12-30
**Applies to:** `installer/windows/Harbor.wxs`, `crates/harbor-server/src/tray.rs`, `scripts/tests/test_package_windows.ps1`
**Enforced by:** `scripts/tests/test_package_windows.ps1`, `crates/harbor-server/src/tray/tests.rs`, `wix msi validate`
**Revisit when:** Harbor replaces WiX MSI with a custom bootstrapper/installer format, changes resident tray shutdown semantics, or adopts signed Windows releases that alter MSI performance bottlenecks.
**Extends:** [ADR 0057](./0057-windows-installation-and-portable-isolation.md), [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)

## Context

Harbor retains WiX 5.0.2 MSI ([ADR 0057](./0057-windows-installation-and-portable-isolation.md)) to preserve built-in auto-updater compatibility ([auto-update.md](../spec/auto-update.md)), per-user/per-machine scope isolation, and standard Windows Installer semantics. Replacing WiX MSI with an `.exe` installer (such as Inno Setup, NSIS, or WiX Burn) or bundling a standalone `uninstall.exe` was rejected to avoid reworking the auto-updater handoff and expanding the unsigned executable surface.

Previously, `HarborScopeDlg` executed before existing-install detection, `APPLICATIONFOLDER` was not persisted across upgrades, the Start Menu exposed no uninstall shortcut, `Harbor.wxs` omitted `MSIFASTINSTALL` / high cabinet compression / non-advertised shortcuts, and `harbor-server.exe`'s hidden tray window did not handle `WM_CLOSE`, `WM_QUERYENDSESSION`, or `WM_ENDSESSION` for Windows Installer Restart Manager.

## Decision

- Run `AppSearch` before interactive scope selection and `LaunchConditions`; persist `InstallDir` (`[APPLICATIONFOLDER]`) alongside `Installed` under `HKMU\Software\Harbor\Installations` (falling back to scope-default directories when upgrading legacy MSIs lacking `InstallDir`).
- When interactive UI detects a single existing installation scope (with default `ALLUSERS=2 AND MSIINSTALLPERUSER=1` intact), automatically match its scope and remembered `APPLICATIONFOLDER`, skip `HarborScopeDlg`, `LicenseAgreementDlg`, and `InstallDirDlg`, and present `HarborUpgradeDlg` directly while keeping explicit CLI scope overrides, dual-scope conflicts, opposite-scope blocks, and manual downgrade blocks intact.
- Register complete Add/Remove Programs metadata (`ARPPRODUCTICON`, `ARPINSTALLLOCATION`, `ARPHELPLINK`, `ARPURLINFOABOUT`, `ARPCOMMENTS`, `ARPNOMODIFY=1`) and author Start Menu `Harbor` and `Uninstall Harbor` (`[System64Folder]msiexec.exe /x [ProductCode]`) as non-advertised shortcuts in a dedicated `StartMenuShortcuts` component keyed by an `HKCU` registry `KeyPath` (`HKCU\Software\Harbor\StartMenuShortcuts`, required by ICE38/ICE43/ICE57).
- Configure `MSIFASTINSTALL=7` and `<MediaTemplate EmbedCab="yes" CompressionLevel="high" />` to reduce MSI install/upgrade latency and package size.
- Handle `WM_CLOSE`, `WM_QUERYENDSESSION`, and `WM_ENDSESSION` in `crates/harbor-server/src/tray.rs` by dispatching `TrayAction::Quit` (`ServerControl::TrayQuit`) and cleaning up the tray icon so Windows Installer Restart Manager closes the resident daemon cleanly.

## Consequences

- Interactive MSI upgrades recognize existing installations and preserve custom install paths without re-prompting for scope or directory, while preserving [ADR 0057](./0057-windows-installation-and-portable-isolation.md) opposite-scope protection and `harbor-server --apply-update` compatibility.
- Uninstall is discoverable from both Windows `Installed apps` and the Start Menu while preserving `~/.harbor/config.toml`.
- Resident `harbor-server.exe` exits cleanly during MSI upgrades and uninstalls instead of stalling Restart Manager.
