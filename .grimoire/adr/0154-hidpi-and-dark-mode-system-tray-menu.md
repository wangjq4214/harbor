# HiDPI and Dark-Mode Windows System Tray Menu

**Status:** Active
**Date:** 2027-01-01
**Applies to:** `crates/harbor-server/build.rs`, `crates/harbor-server/src/main.rs`, `crates/harbor-server/src/tray.rs`, `crates/harbor-server/src/runtime.rs`, `crates/harbor-server/src/updater/coordinator.rs`, `Cargo.toml`
**Enforced by:** `crates/harbor-server/src/tray/tests.rs`
**Revisit when:** Windows provides a documented public Win32 API replacing `uxtheme.dll` ordinals 135/136 for native dark popup menus, or Harbor replaces the native Win32 tray menu with a custom renderer.

## Context

Unlike `harbor.exe` (which uses `winit` and automatically runs Per-Monitor V2 DPI-aware), `harbor-server.exe` hosts the resident Windows system tray icon and popup context menu directly via Win32 (`CreatePopupMenu`, `TrackPopupMenuEx`, `Shell_NotifyIconW`) ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)). Previously:

- `harbor-server.exe` lacked both a DPI-awareness Windows application manifest and runtime `SetProcessDpiAwarenessContext` / `SetThreadDpiAwarenessContext` calls, causing Windows to bitmap-scale the popup menu fuzzily on displays above 100% scaling (Issue #454).
- `load_tray_icon` used `LoadIconW` rather than sizing the small icon to the monitor's DPI metrics.
- Top-level flat update items (`Check for Updates...`, `Switch Channel to Stable`, `Switch Channel to Nightly`) cluttered the tray menu without showing the version/channel header or active channel.
- Native Win32 popup menus render in a bright light theme even when Windows Dark Mode is active unless the process opts into `uxtheme.dll` dark-mode app mode.

Alternatives considered:

- **Custom owner-drawn or `wgpu` tray popup window:** rejected because `harbor-server.exe` intentionally stays headless without GPU dependencies ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)), and native Win32 menus match OS accessibility, keyboard navigation, and placement semantics.
- **Runtime DPI API only without an embedded manifest:** rejected because embedding the manifest ensures Windows configures process DPI awareness before any thread or module initializes, while keeping the runtime calls as a fallback.
- **Adding an external dark-mode crate:** rejected to avoid extra dependencies and keep static CRT packaging simple ([ADR 0058](./0058-release-only-static-crt.md)) for two tiny dynamic ordinal lookups.

## Decision

- **Per-Monitor V2 DPI awareness:**
  - Embed a Windows application manifest in `crates/harbor-server/build.rs` via `winresource` declaring Windows 10/11 compatibility (`{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}`), `<dpiAware>true/pm</dpiAware>`, and `<dpiAwareness>PerMonitorV2, PerMonitor</dpiAwareness>`.
  - Enable `Win32_UI_HiDpi` on the workspace `windows` dependency (`Cargo.toml`). Reinforce the manifest with `SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)` early in `main.rs` and `SetThreadDpiAwarenessContext(...)` in `run_tray_thread` before creating the hidden tray window.
  - Load the tray icon via `GetDpiForSystem` + `GetSystemMetricsForDpi(SM_CXSMICON / SM_CYSMICON)` + `LoadImageW(..., IMAGE_ICON, ..., LR_SHARED)` (never destroying `LR_SHARED` handles), and handle `WM_DPICHANGED` by reloading the icon and issuing `Shell_NotifyIconW(NIM_MODIFY, ...)`.
- **Dynamic Windows Dark Mode opt-in:**
  - Dynamically load `uxtheme.dll` and resolve ordinals `135` (`SetPreferredAppMode(AllowDark = 1)`) and `136` (`FlushMenuThemes`) once via `OnceLock`, calling them before tray window creation and flushing again on `WM_SETTINGCHANGE("ImmersiveColorSet")`.
  - Silently no-op when the module or ordinals are absent so older Windows versions degrade to the standard light menu without failing.
- **Minimal tray context menu structure:**
  - Keep the top-level menu minimal: a disabled read-only version/instance header (`format_tray_header`), default bold `Open / Focus Window` (`SetMenuDefaultItem`), `New Tab`, an `Updates` submenu (`Check for Updates...` plus radio-checked `Stable` / `Nightly`), and `Quit Harbor`.
  - Treat `Stable` and `Nightly` inside the tray `Updates` submenu as pure session-scoped radio channel selections with an always-selected default (`resolve_channel_plan`, defaulting unbranded/stable builds to `Stable` and nightly builds to `Nightly`). Selecting a channel updates the radio mark and clears any stale cross-channel update candidate without starting a network check; network checks run only when clicking `Check for Updates...` (Command Palette `SwitchUpdateChannel` remains an immediate check-and-switch action).
  - Sync the radio checkmark from `UpdateCoordinator::effective_channel` on startup, config reload, and channel selection via an atomic channel field on `TrayHandle`.

## Consequences

- Tray popup menus, submenus, and notification-area icons render crisply across single-monitor HiDPI and mixed-DPI multi-monitor displays and follow Windows light/dark theme changes live.
- No extra Cargo dependencies or CRT linkage changes are introduced ([ADR 0058](./0058-release-only-static-crt.md)), and existing Restart Manager shutdown handling ([ADR 0151](./0151-windows-msi-upgrade-detection-uninstall-and-restart-manager.md)) and `--no-tray` / `HARBOR_SERVER_NO_TRAY` headless runs remain unaffected.
- Dark-mode tray menus rely on the widely used undocumented `uxtheme.dll` ordinals `135` and `136`; if a future Windows build alters or removes them, Harbor falls back silently to default OS menu styling rather than crashing or losing functionality.
