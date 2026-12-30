# Windows releases and updates

English | [Chinese (zh-CN)](../zh-CN/app/releases.md)

[Application guide](README.md) · [Getting started](getting-started.md) · [Configuration](configuration.md)

## Choose a format

Windows packages use these names:

- `harbor-<version>-windows-x64.msi`
- `harbor-<version>-windows-x64-portable.zip`

Check the project's release listing for available downloads; these names alone do not mean a release has been published. Packages contain an x64 application, not native ARM64 or x86 application builds. Packages are unsigned and may trigger unknown-publisher or SmartScreen warnings; verify their origin before running them.

### Rolling nightly pre-release

Every non-documentation merge to `main` (and manual `workflow_dispatch` runs) updates a single rolling GitHub Pre-release tagged `nightly`. It is always marked as a pre-release (never `latest`) and exposes fixed, version-independent asset names for local auto-update tooling:

- `harbor-nightly-windows-x64.msi`
- `harbor-nightly-windows-x64-portable.zip`
- `manifest.json` (`schema_version: 1` metadata with `channel`, `tag`, `version`, `display_version`, `build_number`, `commit`, `published_at`, `run_url`, and per-asset `name`, `sha256`, `size`, and `download_url`)
- `SHA256SUMS.txt` (SHA-256 digests for `harbor-nightly-windows-x64.msi` and `harbor-nightly-windows-x64-portable.zip`)

Tagged stable releases (`v<version>`) also embed `channel = "stable"` and commit metadata and publish matching `manifest.json` (`schema_version: 1`) and `SHA256SUMS.txt` assets alongside `harbor-<version>-windows-x64.msi` and `harbor-<version>-windows-x64-portable.zip`.

Nightly builds embed `channel`, `build_number`, and `commit` at compile time without changing the MSI `MAJOR.MINOR.PATCH` `ProductVersion`, so local auto-update scripts can compare the installed binary directly against `manifest.json`:

```powershell
$local = (harbor.exe --version --json | ConvertFrom-Json)
$remote = Invoke-RestMethod 'https://github.com/wangjq4214/harbor/releases/download/nightly/manifest.json'
if ($local.commit -cne $remote.commit) {
    Write-Output "Update available: $($local.display_version) -> $($remote.display_version)"
}
```

Check the `nightly` pre-release listing on GitHub Releases for the latest commit SHA and checksums. Manual `workflow_dispatch` runs on non-`main` branches still execute `quick` and `package` and upload Actions artifacts, but skip publishing so the rolling `nightly` pre-release is never overwritten by another branch.

### Built-in channel-aware auto-update

Harbor includes a built-in, channel-aware updater on Windows with manual `nightly` <-> `stable` channel switching:

- **Automatic channel detection:** Under default `[update].channel = "auto"`, packaged `nightly` builds check `https://github.com/wangjq4214/harbor/releases/download/nightly/manifest.json` (comparing `build_number` and `commit`), and packaged `stable` builds check `https://github.com/wangjq4214/harbor/releases/latest/download/manifest.json` (comparing `MAJOR.MINOR.PATCH`). Local unbranded development builds skip automatic background checks by default while keeping manual checks available.
- **Explicit user confirmation:** Background checks surface non-focus-stealing notices (or tray balloons when headless) and never download, install, or restart silently. Confirming an update in the in-window overlay shows current vs. target version/channel, package format and MSI scope, SHA-256 verification status, and active session count (with `Cancel` focused by default). When triggered from the system tray with no open window, Harbor opens or focuses `harbor.exe` to present the same confirmation overlay.
- **Manual channel switching without rewriting `config.toml`:** Use the Command Palette (`Update: Check for updates`, `Update: Install available update`, `Update: Switch channel to Stable`, `Update: Switch channel to Nightly`) or the system tray menu to switch between `nightly` and `stable` in either direction, including same-version transitions. UI switches apply as a one-shot transition plus a session-scoped runtime override without modifying `config.toml`; if `config.toml` explicitly pins the opposite channel, Harbor warns that future restarts will follow `config.toml` unless changed or reset to `"auto"`.
- **MSI upgrades and guided downgrades:** Upgrades preserve the existing scope (current-user or all-users) and `APPLICATIONFOLDER`; cross-scope switching remains blocked. `Harbor.wxs` continues to block direct manual downgrades to a strictly lower `MAJOR.MINOR.PATCH` version. When switching a higher-version `nightly` MSI to a lower `stable` release through the updater, Harbor displays an explicit downgrade warning and—after confirmation—cleanly uninstalls the existing MSI and immediately installs the verified `stable` MSI in the same scope and directory while preserving `~/.harbor/config.toml`.
- **Portable ZIP atomic updates:** In `harbor.portable` mode, Harbor extracts the verified archive beside the executable and atomically swaps `harbor.exe`, `harbor-server.exe`, `conpty/`, `LICENSE`, and `config.example.toml` together with automatic rollback on failure. `harbor.portable`, adjacent `config.toml`, and local JSON state files are preserved, and `~/.harbor/config.toml` is never read or written.

### MSI installation and upgrades

The installer offers current-user installation (default, in a user-owned directory) or all-users installation (Program Files, requiring administrator authorization). It registers Windows **Installed apps** metadata (including icon and install location) and creates Start Menu **Harbor** and **Uninstall Harbor** shortcuts, without modifying `PATH` by default. Settings use the launching user's `~/.harbor/config.toml`.

When you run a newer or same-version MSI interactively on a machine that already has Harbor installed in one scope, the installer automatically detects the existing scope and remembered install directory, skips the scope and directory prompts, and offers an in-place upgrade confirmation directly. If `harbor-server.exe` is running in the system tray during an upgrade or uninstall, it shuts down cleanly when signaled by Windows Installer.

For an upgrade, use a newer stable MSI or a consecutive same-version MSI (such as rolling `nightly` pre-releases built from the same `MAJOR.MINOR.PATCH` version) in the **same scope**. Downgrades to a strictly lower `MAJOR.MINOR.PATCH` version remain blocked. To switch scope, uninstall first (from Windows **Installed apps** or Start Menu **Uninstall Harbor**), then install in the desired scope; an opposite-scope installation blocks installation. Uninstall preserves user configuration (`~/.harbor/config.toml`). Back up your configuration before changing versions.

### Portable ZIP

Extract the complete ZIP into a directory you control and launch `harbor.exe`. The adjacent `harbor.portable` file selects adjacent `config.toml`, regardless of the working directory. To customize, copy the supplied `config.example.toml` to `config.toml` and edit it. Harbor does not create or overwrite this file. Missing or invalid portable settings use [startup recovery](configuration.md#startup-versus-reload), **never home-configuration fallback**.

Move the whole directory, including configuration, marker, and runtime, to carry settings. Restart Harbor after adding or removing the marker. To update, close Harbor, extract the new complete package, and preserve your chosen `config.toml`; do not mix runtime DLL or host versions.

Portable means **configuration portability**, not a no-trace sandbox: release logs still use `~/.harbor/harbor.log`, and child shells may keep histories or other data elsewhere.

## Required runtime payload

Keep `harbor.exe` and its complete adjacent `conpty/` directory together:

```text
harbor.exe
conpty/
  conpty.dll
  x64/OpenConsole.exe
  arm64/OpenConsole.exe
  x86/OpenConsole.exe
  LICENSE
  VERSION
```

The ARM64 and x86 hosts allow native-host selection under emulation; they do not change the application's architecture. Both formats also include the Harbor license and example configuration; the ZIP adds the portable marker. Harbor loads the bundled runtime relative to the executable, not from PATH or the Windows inbox runtime. See the [runtime restoration guide](../../third_party/conpty/README.md).

## Build a package locally

From a Windows checkout:

```powershell
./scripts/packaging/package_windows.ps1
```

Prerequisites: PowerShell 5.1+, stable Rust with `x86_64-pc-windows-msvc`, Visual Studio C++ build tools, and network access for dependencies. MSI additionally needs the .NET 8+ SDK and NuGet access for WiX tooling. ZIP-only packaging does not need WiX or .NET:

```powershell
./scripts/packaging/package_windows.ps1 -Format Zip
```

Output goes to `target/dist/` by default. Use `-Format Msi` for MSI only or `-OutputDirectory <path>` to choose another output directory. Local packaging does not need GitHub credentials.

## Release tiers and declared exclusions

Harbor separates Windows releases into two readiness tiers so release notes accurately reflect verified coverage and explicit exclusions:

### Windows Preview

- **Scope:** Core terminal engine, primary reflow, Unicode width/emoji/Nerd Font rendering, client-server architecture with resident Windows system tray, live configuration reload, literal search, command palette, named profiles and Quick Save, split panes, bounded OSC 133 prompt/output workflows and split-only OSC 7 CWD inheritance, transport-gated Kitty keyboard protocol and static Kitty graphics, bounded rolling logs and `crash-*.log` reporting, headless `harbor --diagnostics` and Command Palette diagnostic export, and validated x64 MSI / portable ZIP packaging.
- **Declared exclusions:** Zero-configuration shell-profile injection, Kitty protocol passthrough over `tmux`/Classic Console/unverified SSH transports, OSC 52 clipboard reads, native Unix PTY support, and code signing / SmartScreen reputation (packages are unsigned).

### Windows Daily-use

- **Scope:** All **Windows Preview** requirements, plus completed Windows packaging and operational verification:
  - Non-elevated current-user MSI install, administrator machine-wide MSI install launched by an ordinary user, same-scope upgrade across distinct binary versions, uninstall, opposite-scope block, and portable ZIP isolation/relocation/malformed-config checks.
  - Live stable-tag GitHub release publication and downloaded-asset smoke checks.
  - Archived executed `.github/workflows/parser-fuzz.yml` (`corpus-replay` and `scheduled-campaign`) and `windows-quality-gates.yml` passes.
  - Passing failure-mode, redaction, ConPTY, and `dx12-warp` resilience verification plus representative Windows daily-use dogfood observations.

### Configuration upgrades

Upgrading Harbor **never automatically rewrites** user `config.toml` files (standard or `harbor.portable`). Unknown or removed ordinary keys trigger startup/reload warnings without modifying the file on disk. Review the [configuration migration policy](configuration.md#compatibility-and-non-mutating-migration) and back up `config.toml` before upgrading.
