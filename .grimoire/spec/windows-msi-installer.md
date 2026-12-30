# Windows MSI Installer Reliability, Upgrade Recognition, Uninstall, and Performance

**Updated:** 2026-12-30
**Sources:** [Issue #416](https://github.com/wangjq4214/harbor/issues/416), User clarification conversation (2026-12-30), [auto-update.md](./auto-update.md)
**ADRs:** [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md), [ADR 0058](../adr/0058-release-only-static-crt.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md)

## Requirements

1. **Retain WiX MSI format and existing installation contracts ([ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md), [auto-update.md](./auto-update.md)):**
   - Continue building the Windows x64 MSI with pinned WiX 5.0.2 ([Harbor.wxs](../../installer/windows/Harbor.wxs), [build_windows_msi.ps1](../../scripts/packaging/build_windows_msi.ps1)), preserving the stable `UpgradeCode` (`8D8528C4-4752-4A7C-9AC4-15794BE37D83`), embedded cabinet (`<MediaTemplate EmbedCab="yes" />`), static-CRT payload validation ([ADR 0058](../adr/0058-release-only-static-crt.md)), full bundled `conpty/` runtime, `AllowSameVersionUpgrades="yes"`, strict downgrade block for direct manual MSI execution, and opposite-scope block when a caller explicitly targets the other scope.
   - Preserve full compatibility with Harbor's built-in auto-updater ([install.rs](../../crates/harbor-server/src/updater/install.rs), [applier.rs](../../crates/harbor-server/src/updater/applier.rs)), which detects `Software\Harbor\Installations\Installed` and invokes `msiexec /i` and `msiexec /x` with `ALLUSERS`, `MSIINSTALLPERUSER`, and `APPLICATIONFOLDER`.

2. **Automatic recognition of existing installations and in-place upgrade UX:**
   - Execute `AppSearch` before `HarborScopeDlg`, `SetALLUSERS`, and `FindRelatedProducts` so the installer detects an existing Harbor installation (`HKCU` or `HKLM` `Software\Harbor\Installations\Installed`) prior to showing interactive UI.
   - Persist the installed `APPLICATIONFOLDER` under `HKMU\Software\Harbor\Installations\InstallDir` (alongside `Installed`) and set `ARPINSTALLLOCATION` so subsequent upgrades restore the previously chosen install directory automatically.
   - *(Explicit assumption)* When upgrading from an older Harbor MSI that did not yet write `InstallDir`, fall back to the standard default directory for the detected scope (`[LocalAppDataFolder]Apps\Harbor` for per-user, `[HARBOR_NATIVE_PROGRAM_FILES]\Harbor` for per-machine).
   - When a single existing installation scope is detected during interactive UI, automatically match its scope (`ALLUSERS` / `MSIINSTALLPERUSER`) and saved `APPLICATIONFOLDER`, skip `HarborScopeDlg`, `LicenseAgreementDlg`, and `InstallDirDlg`, and present an upgrade confirmation directly so the user sees that Harbor detected the existing installation and will upgrade in place.
   - *(Explicit assumption)* If both `HKCU` and `HKLM` `Software\Harbor\Installations\Installed` keys exist simultaneously (anomalous dual-scope state), do not silently pick a side; keep the existing opposite-scope conflict guard active.
   - Preserve explicit command-line scope overrides (`ALLUSERS=1` or `MSIINSTALLPERUSER=1`) and keep `LaunchCondition` blocking opposite-scope installations per [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md).

3. **Discoverable and clean uninstall experience:**
   - Register complete, verified Windows Add/Remove Programs (`Installed apps` / `Programs and Features`) metadata: `ARPPRODUCTICON`, `ARPINSTALLLOCATION`, `ARPHELPLINK`, `ARPURLINFOABOUT`, `ARPCOMMENTS`, and `ARPNOMODIFY=1` (since `HarborApplication` has a single non-optional feature).
   - Add a Start Menu `Uninstall Harbor` shortcut in `ApplicationProgramsFolder` invoking `[System64Folder]msiexec.exe /x [ProductCode]`, authored as a non-advertised shortcut with valid per-component `HKCU` registry `KeyPath` (`HKCU\Software\Harbor\StartMenuShortcuts`, passing `wix msi validate` ICE38/ICE43/ICE57 checks).
   - Uninstall must remove installed files and Start Menu entries cleanly while preserving `~/.harbor/config.toml` and user data.

4. **Graceful `harbor-server.exe` shutdown during MSI upgrade and uninstall ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)):**
   - Handle `WM_CLOSE`, `WM_QUERYENDSESSION`, and `WM_ENDSESSION` in `harbor-server`'s tray window procedure ([tray.rs](../../crates/harbor-server/src/tray.rs)) by triggering clean `ServerControl::Shutdown` (removing the tray icon and exiting the server cleanly instead of destroying only the hidden window).
   - Integrate clean shutdown with Windows Installer Restart Manager / WiX `util:CloseApplication` (`WixToolset.Util.wixext/5.0.2` if needed) so upgrading or uninstalling while `harbor-server.exe` is resident in the system tray does not stall on `FilesInUse` or force a reboot prompt.

5. **Measured MSI installation and upgrade performance optimization ([Issue #416](https://github.com/wangjq4214/harbor/issues/416)):**
   - Capture before/after phase-by-phase timing baselines from verbose `msiexec /L*v` logs across: fresh per-user install, fresh per-machine (`Program Files`) install, and same-scope in-place upgrade (both idle and with `harbor.exe` / `harbor-server.exe` running).
   - Evaluate and apply optimizations for bottlenecks confirmed by the baseline logs, specifically:
     - Configuring `MSIFASTINSTALL` (avoiding unnecessary System Restore point creation and redundant costing/rollback overhead where safe).
     - Tuning `<MediaTemplate EmbedCab="yes" CompressionLevel="..." />` to balance MSI file size (currently ~14.9 MB vs. ~7.55 MB portable ZIP) and extraction speed.
     - Converting Start Menu shortcuts from `Advertise="yes"` to `Advertise="no"` (eliminating advertised-shortcut registration and self-healing overhead while passing `wix msi validate`).
     - Evaluating `MajorUpgrade` scheduling (`afterInstallInitialize` vs. `afterInstallExecute`) alongside clean `harbor-server.exe` shutdown.
   - Demonstrate a measurable reduction in end-to-end MSI install/upgrade wall-clock time.

6. **Documentation and verification gates:**
   - Update [docs/app/releases.md](../../docs/app/releases.md) and [docs/zh-CN/app/releases.md](../../docs/zh-CN/app/releases.md) in lockstep ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)) to document automatic upgrade detection, remembered install directory, and Start Menu / Settings uninstall entry points.
   - Extend [test_package_windows.ps1](../../scripts/tests/test_package_windows.ps1) (`-MsiPath`) to verify the updated MSI tables, properties, registry searches, ARP metadata, shortcuts, and `wix msi validate` compliance.

## Solution

- **Installer authoring ([Harbor.wxs](../../installer/windows/Harbor.wxs), [build_windows_msi.ps1](../../scripts/packaging/build_windows_msi.ps1)):**
  - Reorder `AppSearch` ahead of scope selection and `FindRelatedProducts`, read persisted `InstallDir` alongside `Installed` in both `HKCU` and `HKLM`, and restore matching scope (`ALLUSERS` / `MSIINSTALLPERUSER`) and `APPLICATIONFOLDER` before `CostFinalize` when upgrading interactively (preserving explicit CLI properties and opposite-scope blocking).
  - Add an upgrade confirmation UI flow that skips `HarborScopeDlg`, `LicenseAgreementDlg`, and `InstallDirDlg` when a single existing installation is detected.
  - Persist `HKMU\Software\Harbor\Installations\InstallDir`, configure complete ARP properties (`ARPINSTALLLOCATION`, `ARPPRODUCTICON`, `ARPHELPLINK`, `ARPURLINFOABOUT`, `ARPCOMMENTS`, `ARPNOMODIFY=1`), switch Start Menu shortcuts to `Advertise="no"` with ICE-compliant `HKCU` registry `KeyPath` (`HKCU\Software\Harbor\StartMenuShortcuts`), add the `Uninstall Harbor` shortcut, and apply `MSIFASTINSTALL`, tuned `<MediaTemplate CompressionLevel="..." />`, and Restart Manager / `util:CloseApplication` handling confirmed by `msiexec /L*v` profiling.
- **Daemon shutdown handling ([tray.rs](../../crates/harbor-server/src/tray.rs)):**
  - Handle `WM_CLOSE`, `WM_QUERYENDSESSION`, and `WM_ENDSESSION` in `tray_wnd_proc` to dispatch `ServerControl::Shutdown`, cleanly removing the tray icon and terminating `harbor-server.exe` when signaled by Windows Installer Restart Manager or OS shutdown.
- **Verification & documentation ([test_package_windows.ps1](../../scripts/tests/test_package_windows.ps1), [docs/app/releases.md](../../docs/app/releases.md), [docs/zh-CN/app/releases.md](../../docs/zh-CN/app/releases.md)):**
  - Add MSI database assertions for the updated properties, registry entries, ARP metadata, shortcuts, and upgrade costing/detection paths, and update bilingual Windows release/install documentation.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Installation state registry | [Harbor.wxs](../../installer/windows/Harbor.wxs) ↔ `harbor-server` updater ([install.rs](../../crates/harbor-server/src/updater/install.rs), [applier.rs](../../crates/harbor-server/src/updater/applier.rs)) | `HKCU`/`HKLM` `Software\Harbor\Installations\Installed` and `InstallDir`; explicit `ALLUSERS`, `MSIINSTALLPERUSER`, and `APPLICATIONFOLDER` CLI overrides | Consistent scope, `ProductCode`, and install-directory detection without interfering with silent or guided `--apply-update` invocations |
| Pre-UI detection & upgrade flow | [Harbor.wxs](../../installer/windows/Harbor.wxs) UI/execute sequences ↔ Windows Installer (`msiexec`) | `AppSearch` executed before scope resolution and `FindRelatedProducts`; single-scope detection or legacy default-dir fallback | Automatic scope/directory restoration, skipped fresh-install prompts during upgrades, and preserved opposite-scope / downgrade blocks |
| Graceful resident daemon exit | Windows Installer Restart Manager / `CloseApplication` ↔ `harbor-server.exe` ([tray.rs](../../crates/harbor-server/src/tray.rs)) | `WM_CLOSE` / `WM_QUERYENDSESSION` / `WM_ENDSESSION` delivered to the hidden tray window | Clean `ServerControl::Shutdown` and tray icon cleanup without `FilesInUse` stalls or reboot prompts |
| MSI build & validation gate | [build_windows_msi.ps1](../../scripts/packaging/build_windows_msi.ps1) ↔ [test_package_windows.ps1](../../scripts/tests/test_package_windows.ps1) | Pinned WiX 5.0.2 toolset (`WixToolset.UI.wixext` and `WixToolset.Util.wixext` if used) and built `.msi` | Passing `wix msi validate` (no ICE errors) plus automated MSI table/property/costing regression checks |

## End-to-End Tests

### Fresh per-user and per-machine MSI install
- **Given:** No Harbor installation exists in `HKCU` or `HKLM`.
- **When:** The user runs the MSI interactively, selects either `Only me` (with default or custom directory) or `All users`, and completes installation.
- **Then:** Harbor installs to the selected `APPLICATIONFOLDER`, writes `Installed` and `InstallDir` under the corresponding `HKCU` or `HKLM` key, exposes full metadata in Windows `Installed apps` (icon, install location, help/about links, no Modify action), and creates Start Menu `Harbor` and `Uninstall Harbor` shortcuts.

### Interactive in-place upgrade recognition and directory memory
- **Given:** An existing per-user or per-machine Harbor MSI installation (either at a custom `APPLICATIONFOLDER` with `InstallDir` recorded, or a legacy install without `InstallDir`).
- **When:** The user runs a newer (or same-version) MSI interactively.
- **Then:** The installer detects the installed scope and `APPLICATIONFOLDER` (falling back to the scope default for legacy installs), skips `HarborScopeDlg`, `LicenseAgreementDlg`, and `InstallDirDlg`, presents an upgrade confirmation directly, and upgrades in place into the same scope and directory.

### Upgrade and uninstall with resident `harbor-server.exe` running
- **Given:** Harbor is installed and `harbor-server.exe` is running resident in the Windows system tray ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
- **When:** The user upgrades via the new MSI or uninstalls Harbor.
- **Then:** Windows Installer cleanly closes `harbor-server.exe` via `WM_CLOSE` / Restart Manager handling without hanging on `FilesInUse` or requiring a system reboot.

### Discoverable and clean uninstall
- **Given:** Harbor is installed via MSI and `~/.harbor/config.toml` exists.
- **When:** The user triggers uninstall via Windows `Installed apps` or the Start Menu `Uninstall Harbor` shortcut.
- **Then:** Installed binaries, shortcuts, and `Software\Harbor\Installations` registration are removed cleanly while `~/.harbor/config.toml` is preserved.

### Preserved safety guards and auto-updater compatibility
- **Given:** An existing installation in one scope (or at a higher `MAJOR.MINOR.PATCH` version).
- **When:** (a) A caller explicitly passes opposite-scope properties on the command line, (b) a user runs a strictly lower-version MSI directly, or (c) `harbor-server --apply-update` invokes `msiexec /i` or guided `/x` + `/i`.
- **Then:** (a) Opposite-scope installation is blocked ([ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)), (b) direct manual downgrade is blocked, and (c) built-in auto-updater upgrades and guided downgrades succeed as specified in [auto-update.md](./auto-update.md).

### Measured MSI performance improvement
- **Given:** Verbose `msiexec /L*v` baseline logs captured before optimization across fresh per-user install, fresh per-machine install, and same-scope upgrade (idle and with `harbor-server.exe` running).
- **When:** The same matrix is captured after applying the MSI optimizations.
- **Then:** Before/after phase-by-phase log comparisons demonstrate a measurable reduction in end-to-end install/upgrade wall-clock time.

## Decisions

- **Choice:** Retain WiX 5.0.2 MSI and expand [Issue #416](https://github.com/wangjq4214/harbor/issues/416) to cover MSI performance, automatic upgrade recognition/directory memory, resident daemon shutdown, and uninstall UX together.
  - **Reason/source:** Confirmed by user (2026-12-30, A1); preserves [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md) and built-in updater compatibility ([auto-update.md](./auto-update.md)) without introducing a separate `.exe` bootstrapper.
- **Choice:** Detect existing installation scope and directory before interactive UI, automatically matching scope/directory and jumping straight to an upgrade confirmation (skipping scope, license, and directory pages), while keeping opposite-scope conflicts blocked.
  - **Reason/source:** Confirmed by user (2026-12-30, A2); honors [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md) no-silent-scope-switching rules while fixing upgrade detection.
- **Choice:** Complete Windows `Installed apps` (ARP) metadata and add a Start Menu `Uninstall Harbor` shortcut (`msiexec.exe /x [ProductCode]`), rather than bundling a standalone `uninstall.exe`.
  - **Reason/source:** Confirmed by user (2026-12-30, A3); provides visible uninstall discovery using native Windows Installer semantics.
- **Choice:** *(Explicit assumption)* Fall back to scope-default directories when upgrading legacy Harbor MSIs lacking `InstallDir`, and keep the existing conflict guard active if both `HKCU` and `HKLM` keys are simultaneously present.
  - **Reason/source:** Required for safe backward compatibility with already-shipped MSIs without silently choosing a scope in an ambiguous dual-install state.

## Test Plan

- **MSI validation & packaging regression:** Run `scripts/tests/test_package_windows.ps1 -MsiPath ...` and `wix msi validate` verifying embedded cab, `Upgrade` table rules, `AppSearch`/scope sequencing, `InstallDir` persistence, ARP properties, and non-advertised shortcuts.
- **Daemon shutdown unit/integration tests:** Verify `harbor-server` tray window handling for `WM_CLOSE`, `WM_QUERYENDSESSION`, and `WM_ENDSESSION` dispatches `ServerControl::Shutdown`.
- **Windows profiling & install matrix:** Record before/after `msiexec /L*v` logs for fresh per-user, fresh per-machine, idle upgrade, upgrade with `harbor-server.exe` running, Start Menu / Settings uninstall, opposite-scope block, and auto-updater compatibility.
- **Repo quality gates:** Run `pwsh -NoProfile -File scripts/dev/check_quick.ps1` and `cargo test --workspace`.

## Out of Scope

- Replacing WiX MSI with an `.exe` installer (Inno Setup, NSIS, WiX Burn) or shipping a standalone `uninstall.exe` executable.
- Automatic cross-scope switching (current-user <-> all-users continues to require explicit uninstall per [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)).
- Code signing or SmartScreen reputation bypass (packages remain unsigned).
- Winget / Scoop packaging ([Issue #333](https://github.com/wangjq4214/harbor/issues/333)).

## Future Evolution

- After implementation and verification in `grimoire-loop`, review whether [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md) should be updated via `grimoire-record` to document `InstallDir` persistence, pre-UI upgrade detection, and Restart Manager shutdown guarantees.
- Re-evaluate installer timing and SmartScreen behavior if Harbor adopts signed Windows releases.
