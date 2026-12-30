# Channel-Aware Auto-Update

**Updated:** 2026-12-29
**Sources:** [Issue #415](https://github.com/wangjq4214/harbor/issues/415), [Issue #333](https://github.com/wangjq4214/harbor/issues/333), User clarification conversation (2026-12-29)
**ADRs:** [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md), [ADR 0058](../adr/0058-release-only-static-crt.md), [ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md), [ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md)

## Requirements

1. **Release metadata parity across `stable` and `nightly`:**
   - Embed compile-time build metadata (`HARBOR_BUILD_CHANNEL`, `HARBOR_BUILD_COMMIT`, `HARBOR_BUILD_NUMBER`) consistently so `nightly` builds identify as `nightly` and tagged stable releases in [windows-release.yml](../../.github/workflows/windows-release.yml) / [windows-quality-gates.yml](../../.github/workflows/windows-quality-gates.yml) identify as `stable` (with commit metadata) instead of `null` in `harbor.exe --version --json` ([build.rs](../../build.rs), [src/cli.rs](../../src/cli.rs)).
   - *(Explicit assumption)* Embed identical `HARBOR_BUILD_CHANNEL`, `HARBOR_BUILD_COMMIT`, and `HARBOR_BUILD_NUMBER` into both `harbor.exe` ([build.rs](../../build.rs)) and `harbor-server.exe` ([crates/harbor-server/build.rs](../../crates/harbor-server/build.rs)) so the resident daemon can detect its own channel and build identity without querying the client.
   - Publish machine-readable `manifest.json` (`schema_version: 1` compatible with [prepare_nightly_release.py](../../scripts/packaging/prepare_nightly_release.py)) and `SHA256SUMS.txt` alongside `harbor-<version>-windows-x64.msi` and `harbor-<version>-windows-x64-portable.zip` for stable releases, matching the metadata contract already published by [windows-prerelease.yml](../../.github/workflows/windows-prerelease.yml).
   - *(Explicit assumption)* Discover the latest stable release metadata from `https://github.com/wangjq4214/harbor/releases/latest/download/manifest.json` (symmetric with `https://github.com/wangjq4214/harbor/releases/download/nightly/manifest.json`) to avoid GitHub REST API unauthenticated rate limits.

2. **Automatic channel detection, comparison, and non-intrusive background checking:**
   - Default `[update].channel` to `"auto"`: binaries built with `channel == "nightly"` track `nightly`, and binaries built with `channel == "stable"` track `stable`.
   - Compare local build metadata against the target channel's remote manifest:
     - On `nightly` -> `nightly`, compare `commit` and `build_number` (not `MAJOR.MINOR.PATCH` alone).
     - On `stable` -> `stable`, compare SemVer `version` (`MAJOR.MINOR.PATCH`).
     - When switching channels (`nightly` -> `stable` or `stable` -> `nightly`), treat the target channel's latest build as a valid transition even when `MAJOR.MINOR.PATCH` is equal.
     - Detect when an MSI `nightly` -> `stable` switch targets a strictly lower `MAJOR.MINOR.PATCH` version (downgrade case).
   - Default background checks to enabled for packaged `stable` and `nightly` builds (`[update]` defaults: `channel = "auto"`, `check = true`, `check_interval_hours = 24`), checking shortly after `harbor-server` startup and every configured interval thereafter.
   - Local dev/unbranded builds (missing embedded release channel) skip automatic background checks by default while still supporting on-demand manual checks.
   - Surface available updates non-intrusively via Harbor's floating notification overlay ([ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md), without stealing focus) and system tray notification/status ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).

3. **Manual channel switching (`nightly` <-> `stable`) without mutating `config.toml`:**
   - Add an `[update]` table in `config.toml` with `channel = "auto" | "stable" | "nightly"` (default `"auto"`), `check = bool` (default `true` on packaged builds), and `check_interval_hours` (default `24`), following Harbor's startup field fallback and strict atomic live reload semantics ([ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md)).
   - Never automatically rewrite or mutate user `config.toml` files (standard or `harbor.portable`).
   - Expose interactive commands in the Command Palette ([ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md)) and Windows System Tray menu ([crates/harbor-server/src/tray.rs](../../crates/harbor-server/src/tray.rs)) to check for updates and manually switch between `nightly` and `stable` (`release`).
   - Treat UI-initiated channel switches as a one-shot transition plus a session-scoped runtime override in `harbor-server`: installing the target channel binary naturally switches future `"auto"` runs to that channel. If `config.toml` explicitly pins `[update].channel` to the opposite channel, warn the user in the confirmation/notice that future restarts will follow `config.toml` unless changed or set back to `"auto"`.

4. **User-confirmed download, SHA-256 verification, and Windows update handoff:**
   - Never download, apply, or restart silently or forcefully; downloading, checksum verification, and applying occur only after explicit user confirmation.
   - *(Explicit assumption)* Use the existing Liquid Glass `In-Window Confirmation Overlay` (`PopupSlot`, [ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md)) with default focus on Cancel for all update/channel-switch confirmations. When triggered from the Windows System Tray with no open GUI window, launch or focus `harbor.exe` to present the same confirmation overlay rather than spawning a separate native Win32 dialog.
   - Present actionable details before applying: current vs. target version/channel, package format (`MSI` or `Portable ZIP`) and MSI scope (when installed), SHA-256 verification status, downgrade warning (when applicable), `config.toml` pin advisory (when applicable), and active terminal session count that will close on restart.
   - Verify downloaded package SHA-256 digest (and byte size) against the fetched `manifest.json` / `SHA256SUMS.txt` before executing any applier. Reject mismatched digests, non-HTTPS URLs, or malformed manifests without touching installed files.
   - **MSI installations ([ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)):**
     - Preserve the existing installation scope (current-user or all-users) and install directory (`APPLICATIONFOLDER`); never switch scopes automatically.
     - Keep [Harbor.wxs](../../installer/windows/Harbor.wxs) blocking direct manual downgrades to a strictly lower `MAJOR.MINOR.PATCH` version (while keeping `AllowSameVersionUpgrades="yes"`).
     - For confirmed `nightly` -> `stable` downgrades where the installed `MAJOR.MINOR.PATCH` is strictly higher than the target stable release, execute a guided uninstall-then-install via the detached updater helper (`msiexec /x` followed immediately by `msiexec /i` in the exact same scope and `APPLICATIONFOLDER`), preserving `~/.harbor/config.toml`.
   - **Portable ZIP distributions (`harbor.portable`, [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)):**
     - Perform updates strictly beside the executable; never touch `~/.harbor/config.toml` or machine/registry state.
     - *(Explicit assumption)* Atomically replace `harbor.exe`, `harbor-server.exe`, the entire `conpty/` directory, `LICENSE`, and `config.example.toml` together (with rollback on failure) so runtime files are never mixed, while strictly preserving `harbor.portable`, `config.toml`, and local JSON state / temp directories.
   - *(Explicit assumption)* After explicit confirmation, coordinate clean shutdown of `harbor.exe` and `harbor-server.exe`, hand off to a detached Windows updater helper, and relaunch `harbor.exe` after successful application.

5. **Bilingual documentation and verification gates:**
   - Update [docs/app/releases.md](../../docs/app/releases.md), [docs/zh-CN/app/releases.md](../../docs/zh-CN/app/releases.md), [docs/app/configuration.md](../../docs/app/configuration.md), and [docs/zh-CN/app/configuration.md](../../docs/zh-CN/app/configuration.md) in lockstep ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)).
   - Keep `harbor-server` and `harbor` release binaries built with static CRT ([ADR 0058](../adr/0058-release-only-static-crt.md)) and preserve instance/portable isolation ([ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md)).
   - Satisfy [Issue #415](https://github.com/wangjq4214/harbor/issues/415) quality gates: `pwsh -NoProfile -File scripts/dev/check_quick.ps1`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, packaging script tests, and Windows end-to-end verification across all four transitions (`nightly` -> `nightly`, `stable` -> `stable`, `stable` -> `nightly`, `nightly` -> `stable` including higher-version-nightly downgrade) and all three install modes (per-user MSI, per-machine MSI, `harbor.portable` ZIP).

## Solution

Split release identity/metadata parity, pure update policy/verification, server-side orchestration, client confirmation UX, and detached Windows apply handoff across clear crate boundaries:

- **Packaging & metadata parity:** Extend [crates/harbor-server/build.rs](../../crates/harbor-server/build.rs) to mirror [build.rs](../../build.rs) build metadata embedding. Inject `HARBOR_BUILD_CHANNEL=stable` and `HARBOR_BUILD_COMMIT` in tagged stable builds ([windows-quality-gates.yml](../../.github/workflows/windows-quality-gates.yml)) and publish `manifest.json` (`schema_version: 1`) plus `SHA256SUMS.txt` in [windows-release.yml](../../.github/workflows/windows-release.yml) alongside [windows-prerelease.yml](../../.github/workflows/windows-prerelease.yml) using a shared staging helper derived from [prepare_nightly_release.py](../../scripts/packaging/prepare_nightly_release.py).
- **Config & pure update core:** Add `[update]` (`UpdateSettings` / `UpdateChannel`) to `harbor-config` ([crates/harbor-config/src/lib.rs](../../crates/harbor-config/src/lib.rs)) with startup field fallback and atomic reload validation. Implement pure, network-free channel resolution, manifest parsing/URL validation, update/downgrade comparison, and streaming SHA-256 verification.
- **Server coordinator & IPC:** *(Explicit assumption)* Bump `harbor-ipc` `PROTOCOL_VERSION` from `28` to `29` ([crates/harbor-ipc/src/lib.rs](../../crates/harbor-ipc/src/lib.rs)). `harbor-server` owns the background check timer, session-scoped manual channel override, HTTPS download, SHA-256 staging inside an isolated portable/instance temp directory, and tray menu actions (launching/focusing `harbor.exe` to display the confirmation overlay when headless).
- **Client UX & confirmation:** Register update commands (`check for updates`, `switch to stable`, `switch to nightly`, `install available update`) in `harbor-app`'s command registry ([crates/harbor-app/src/command/registry.rs](../../crates/harbor-app/src/command/registry.rs)), surface background availability via `ConfigurationNotices` ([crates/harbor-app/src/overlay/notifications.rs](../../crates/harbor-app/src/overlay/notifications.rs)), and extend `ConfirmationKind` / `ConfirmationOverlayState` ([crates/harbor-app/src/overlay/confirmation.rs](../../crates/harbor-app/src/overlay/confirmation.rs), [crates/harbor-app-ui/src/confirmation.rs](../../crates/harbor-app-ui/src/confirmation.rs)) so updates reuse the existing `PopupSlot` Liquid Glass modal.
- **Detached Windows applier:** Upon explicit confirmation, stage the verified package and hand off to a detached Windows helper that waits for clean `harbor.exe` and `harbor-server.exe` exit, performs either same-scope MSI upgrade / guided uninstall-then-install downgrade or atomic Portable ZIP swap with rollback, and relaunches `harbor.exe`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Release metadata publishing | `windows-release.yml` / `windows-prerelease.yml` → GitHub Releases | Versioned MSI and Portable ZIP assets, channel, tag, commit, optional build number | `manifest.json` (`schema_version: 1`) and `SHA256SUMS.txt` at stable `releases/latest/download/` and nightly `releases/download/nightly/` |
| Embedded binary identity | `build.rs` + `crates/harbor-server/build.rs` → `harbor` / `harbor-server` | `HARBOR_BUILD_CHANNEL`, `HARBOR_BUILD_COMMIT`, `HARBOR_BUILD_NUMBER` env vars at build time | Identical compile-time channel, commit, and build metadata in both executables and `harbor.exe --version --json` |
| Update configuration | `harbor-config` `[update]` → `harbor-server` updater | `channel` (`auto`/`stable`/`nightly`), `check`, `check_interval_hours` | Startup fallback defaults and strict atomic live reload without rewriting `config.toml` |
| Client-server update orchestration | `harbor-server` → `harbor-ipc` v29 → `harbor` / `harbor-app` / `harbor-app-ui` | Update status snapshots, check/switch/confirm/cancel commands, active session count, config-pin flag | Non-focus-stealing notices, tray actions, and unified `PopupSlot` confirmation payload (including headless tray launch-to-confirm) |
| Detached Windows applier handoff | `harbor-server` → detached helper → Windows Installer / Portable directory → `harbor.exe` | Verified package path, expected SHA-256, install kind, MSI scope/product/dir or portable root, downgrade flag | Clean process exit wait, scope-preserving MSI upgrade or uninstall-then-install downgrade, atomic Portable ZIP swap with rollback, and `harbor.exe` relaunch |

## End-to-End Tests

### Automatic channel detection and same-channel updates
- **Given:** A packaged `nightly` build and a packaged `stable` build both configured with default `[update]` settings (`channel = "auto"`, `check = true`, `check_interval_hours = 24`).
- **When:** A newer `nightly` build (new `commit` / `build_number`, same `MAJOR.MINOR.PATCH`) and a newer `stable` release (higher `MAJOR.MINOR.PATCH`) are published to their respective `manifest.json` endpoints.
- **Then:** The `nightly` build detects only the newer `nightly` build and the `stable` build detects only the newer `stable` release; both surface non-focus-stealing availability notices without downloading or restarting automatically.

### Manual channel switch via UI without mutating `config.toml`
- **Given:** A running `stable` installation with `config.toml` either using default `channel = "auto"` or explicitly pinning `channel = "stable"`.
- **When:** The user triggers switching to `nightly` from the Command Palette or system tray, confirms the target build (even when `MAJOR.MINOR.PATCH` equals the installed version), and later inspects `config.toml`.
- **Then:** `config.toml` is byte-for-byte unchanged. When pinned to `"stable"`, the confirmation overlay warns that future restarts will follow `config.toml` unless updated or reset to `"auto"`. When using `"auto"`, the newly installed `nightly` binary automatically tracks `nightly` on subsequent startups.

### MSI `nightly` -> `stable` downgrade via guided uninstall-then-install
- **Given:** A per-user or per-machine MSI installation of a higher-version `nightly` build (e.g. `0.2.3-nightly`) with an existing `~/.harbor/config.toml`.
- **When:** The user switches to `stable` (e.g. `0.2.2`), sees the explicit downgrade warning and active session count in the confirmation overlay, and confirms.
- **Then:** Direct manual execution of the `0.2.2` MSI remains blocked by [Harbor.wxs](../../installer/windows/Harbor.wxs). The guided updater cleanly closes `harbor.exe` and `harbor-server.exe`, uninstalls the existing MSI, installs `0.2.2` in the exact same scope and `APPLICATIONFOLDER`, preserves `~/.harbor/config.toml`, and relaunches `harbor.exe`. Opposite-scope switching is never performed.

### Portable ZIP atomic swap, rollback, and isolation
- **Given:** A `harbor.portable` directory containing `config.toml`, `harbor.portable`, local JSON state, `harbor.exe`, `harbor-server.exe`, and `conpty/`.
- **When:** (a) A verified update is confirmed and applied, or (b) a simulated swap error occurs mid-replacement.
- **Then:** In (a), `harbor.exe`, `harbor-server.exe`, `conpty/`, `LICENSE`, and `config.example.toml` are replaced together, `harbor.portable`, `config.toml`, and local state are preserved, `~/.harbor/config.toml` is never read or written, and `harbor.exe` relaunches. In (b), prior runtime files are restored intact with no mixed DLL/EXE state.

### Checksum mismatch, network failure, and cancellation safety
- **Given:** A running Harbor session when an update check encounters a network error, a tampered/mismatched SHA-256 package, or the user presses Escape/Cancel (default focus) in the confirmation overlay.
- **When:** The operation completes or is cancelled.
- **Then:** Active terminal sessions stay open uninterrupted, no installer or file replacement runs, temporary bad downloads are rejected/cleaned up, and a clear error notice is shown on failures.

### Background check gating and headless tray initiation
- **Given:** (a) A local unbranded dev build (no embedded release channel) with default settings, and (b) a packaged build with `harbor-server.exe` running in the tray and no GUI window open.
- **When:** (a) Starts up and waits past startup delay, and (b) receives a tray menu update/channel-switch click.
- **Then:** (a) Performs no automatic background HTTP check while still allowing manual checks. (b) Launches/focuses `harbor.exe` to present the standard `In-Window Confirmation Overlay` rather than a silent apply or separate Win32 modal dialog.

## Decisions

- **Choice:** Handle MSI `nightly` -> `stable` downgrades (when `nightly` `MAJOR.MINOR.PATCH` > latest `stable`) via guided uninstall-then-install in the detached updater after explicit warning confirmation, while keeping [Harbor.wxs](../../installer/windows/Harbor.wxs) blocking direct manual downgrades.
  - **Reason/source:** Confirmed by user (2026-12-29, A1); preserves [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md) scope rules and accidental-downgrade protection.
- **Choice:** Implement UI-initiated channel switches as a one-shot transition plus a session-scoped runtime override in `harbor-server`, never mutating `config.toml`, and warn when `config.toml` pins the opposite channel.
  - **Reason/source:** Confirmed by user (2026-12-29, A2); honors the non-mutating configuration policy in [docs/app/releases.md](../../docs/app/releases.md) and [Issue #415](https://github.com/wangjq4214/harbor/issues/415).
- **Choice:** Enable background update checks by default on packaged `stable`/`nightly` builds (startup delay + 24-hour interval, configurable via `[update]`), while disabling automatic background checks by default on local unbranded dev builds (manual checks still allowed).
  - **Reason/source:** Confirmed by user (2026-12-29, A3).
- **Choice:** *(Explicit assumption)* Publish `schema_version: 1` `manifest.json` and `SHA256SUMS.txt` on stable releases and discover stable updates via `https://github.com/wangjq4214/harbor/releases/latest/download/manifest.json` (symmetric with `releases/download/nightly/manifest.json`).
  - **Reason/source:** Matches existing `nightly` contract in [prepare_nightly_release.py](../../scripts/packaging/prepare_nightly_release.py) and avoids GitHub REST API unauthenticated rate limits.
- **Choice:** *(Explicit assumption)* Embed identical `HARBOR_BUILD_CHANNEL`, `HARBOR_BUILD_COMMIT`, and `HARBOR_BUILD_NUMBER` into both `harbor.exe` and `harbor-server.exe`.
  - **Reason/source:** Required for `harbor-server` (which owns background checks and the tray daemon per [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)) to detect channel independently.
- **Choice:** *(Explicit assumption)* Reuse `In-Window Confirmation Overlay` (`PopupSlot`, [ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md)) for all update confirmations (launching/focusing `harbor.exe` when triggered from the headless tray).
  - **Reason/source:** Keeps a single consistent confirmation UX with `Cancel` default focus and active session warning.
- **Choice:** *(Explicit assumption)* Perform atomic replacement with rollback of `harbor.exe`, `harbor-server.exe`, `conpty/`, `LICENSE`, and `config.example.toml` in Portable ZIP mode, and bump `harbor-ipc` `PROTOCOL_VERSION` from `28` to `29`.
  - **Reason/source:** Prevents mixed ConPTY/EXE runtimes ([ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)) and cleanly transports update state/commands over [harbor-ipc](../../crates/harbor-ipc/src/lib.rs).

## Test Plan

- **Unit & script tests:**
  - `scripts/tests/`: verify `stable` and `nightly` staging produces valid `schema_version: 1` `manifest.json` and `SHA256SUMS.txt` with matching digests, sizes, URLs, and version/channel fields.
  - `harbor-config`: `[update]` parsing, defaults, startup independent field fallback, atomic live reload validation, and invalid-value rejection.
  - Pure updater core: `auto` detection (`nightly` / `stable` / dev unbranded), manual overrides, SemVer vs. commit/build comparison, same-version cross-channel transition, MSI downgrade detection, manifest/HTTPS validation, and streaming SHA-256 verification (pass & mismatch).
  - `harbor-ipc`: `PROTOCOL_VERSION == 29` and codec round-trip tests for update messages.
  - `harbor-server`: mock HTTP check/download/verify flow, dev-build background suppression, session-scoped channel override, config-pin detection, and isolated staging path selection.
  - `harbor-app` / `harbor-app-ui`: Command Palette availability, `ConfigurationNotices` non-focus-stealing display, `ConfirmationOverlayState` details/Cancel-default focus/generation safety, plus `dx12-warp` GPU rendering test.
- **Windows end-to-end verification:**
  - `nightly` -> `nightly`, `stable` -> `stable`, `stable` -> `nightly`, and `nightly` -> `stable` (including strictly higher `MAJOR.MINOR.PATCH` nightly -> lower stable downgrade) across per-user MSI, per-machine MSI, and `harbor.portable` ZIP (verifying zero home-config leakage and intact `config.toml`).
  - Verify `Harbor.wxs` continues to reject direct manual downgrades and opposite-scope installs.
  - Verify Portable ZIP failure rollback leaves prior executables and `conpty/` intact.
- **Local quality gates:**
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`

## Out of Scope

- Silent, unconfirmed, or forced restarts that interrupt active terminal sessions.
- Automatic rewriting or mutation of user `config.toml` files (standard or `harbor.portable`).
- Automatic cross-scope MSI switching (current-user <-> all-users continues to require explicit uninstall per [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)).
- Winget / Scoop packaging from [Issue #333](https://github.com/wangjq4214/harbor/issues/333).
- Code signing / SmartScreen reputation bypass (packages remain unsigned).
- Dedicated Settings UI page (controls live in `config.toml`, Command Palette, and System Tray in v1).

## Future Evolution

- Surface the same `[update]` settings and channel-switch actions in a future Settings UI reusing the IPC v29 contract.
- Add signature verification alongside SHA-256 checksums if Harbor adopts code signing or signed release manifests later.
