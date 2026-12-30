# Windows Installation and Portable Configuration Isolation

**Status:** Active
**Date:** 2026-10-14
**Applies to:** `crates/harbor-config/src/paths.rs`, `installer/windows/Harbor.wxs`, `scripts/packaging/package_windows.ps1`
**Enforced by:** `scripts/tests/test_package_windows.ps1`, `crates/harbor-config/src/tests.rs`
**Revisit when:** Installer scope rules, harbor.portable isolation, or bundled ConPTY architecture coverage change.
**Extended by:** [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md) (`harbor.portable` also scopes the client-server Named Pipe, and distributions ship `harbor-server.exe` alongside `harbor.exe`); [ADR 0151](./0151-windows-msi-upgrade-detection-uninstall-and-restart-manager.md) (pre-UI single-scope upgrade detection, `InstallDir` persistence, Start Menu uninstall shortcut / ARP metadata, `MSIFASTINSTALL=7`, and Restart Manager daemon shutdown).

## Context

Harbor defaults to `~/.harbor/config.toml` and bundles ConPTY with all three host architectures (`x64`, `ARM64`, `x86`). An archive distribution that still reads or writes home-directory settings would not provide true portable isolation, and silently switching MSI installation scopes creates upgrade/permission hazards.

## Decision

- Support selectable per-user and per-machine (`Program Files`) Windows x64 MSI scopes; disallow automatic scope switching or installing an opposite-scope MSI while a current-user-visible installation exists (require explicit uninstall first).
- Identify portable ZIP mode via a `harbor.portable` marker beside `harbor.exe`, shipped only in the portable ZIP. In portable mode, read `config.toml` beside the executable and never read, write, create, or overwrite `~/.harbor/config.toml` automatically.
- Ship the complete executable-relative ConPTY runtime bundle (including `x64`, `ARM64`, and `x86` OpenConsole hosts and notices) in both MSI and portable distributions.

## Consequences

- Installed and portable distributions stay isolated regardless of working directory, and portable settings travel with the archive directory.
