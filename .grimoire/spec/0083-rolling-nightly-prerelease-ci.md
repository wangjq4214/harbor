# Rolling Nightly Windows Pre-release CI

**Spec ID:** 0083
**Status:** Draft
**Date:** 2026-12-25
**Sources:** User requirements conversation (2026-12-25), [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md), [ADR 0058](../adr/0058-release-only-static-crt.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [windows-release.yml](../../.github/workflows/windows-release.yml), [windows-quality-gates.yml](../../.github/workflows/windows-quality-gates.yml)

## Requirements

1. **Automatic `main` trigger, doc-only filter, and concurrency:**
   - Trigger automatically on `push` to `main` and manually via `workflow_dispatch`.
   - Ignore documentation-only pushes to `main` (`docs/**`, `.grimoire/**`, `draft/**`, `**/*.md`) so documentation merges do not trigger Windows release builds; `workflow_dispatch` always runs regardless of changed paths.
   - Restrict the `publish` job to `refs/heads/main` (`if: github.ref == 'refs/heads/main'`) so manual `workflow_dispatch` runs on other branches execute `quick` and `package` and upload Actions artifacts only, without modifying the rolling `nightly` tag or pre-release.
   - Use a dedicated workflow concurrency group with `cancel-in-progress: true` so newer `main` commits supersede in-flight nightly builds rather than queuing stale builds.
   - Run lightweight validation (`quick` checks: documentation checks, repository layout checks, helper script tests, formatting, and package version / fixture lockfile validation) plus release packaging and packaging boundary checks (`package` lane running [package_windows.ps1](../../scripts/packaging/package_windows.ps1) and [test_package_windows.ps1](../../scripts/tests/test_package_windows.ps1)).
   - Omit the full PR `rust-lint-docs`, `rust-tests`, and `rust-gpu-pty` lanes because pull requests targeting `main` already require the `quality` gate in [windows-quality-gates.yml](../../.github/workflows/windows-quality-gates.yml).

2. **Rolling `nightly` GitHub Pre-release and fixed asset contract:**
   - Publish to a single rolling GitHub Pre-release (`prerelease: true`, never marked as `latest`) on the fixed tag `nightly`.
   - Update the `nightly` tag to point to the built `main` commit SHA and publish the complete asset set cleanly (creating the `nightly` release on first run, updating it on subsequent runs, and pruning any unexpected or stale assets so only the contract set remains).
   - Expose fixed, version-independent filenames across Cargo version bumps so local auto-update consumers have stable URLs:
     - `harbor-nightly-windows-x64.msi`
     - `harbor-nightly-windows-x64-portable.zip`
     - `manifest.json`
     - `SHA256SUMS.txt`
   - Generate `manifest.json` as a machine-readable contract for local auto-update consumers containing:
     - Release identity and provenance: `schema_version` (integer, starting at `1`), `channel` (`"nightly"`), `tag` (`"nightly"`), `version` (Cargo `MAJOR.MINOR.PATCH`), `display_version` (SemVer build identity such as `0.2.0-nightly.42+43629dd`), `build_number` (positive integer CI run number, or `null` when omitted), `commit` (full 40-character SHA), `published_at` (UTC RFC 3339 / ISO-8601 timestamp), and `run_url` (GitHub Actions run URL).
     - `assets` entries for `msi` and `portable_zip`, each with `name`, `sha256` (lowercase 64-character hex), `size` (byte count), and `download_url`.
   - Embed optional build metadata (`HARBOR_BUILD_CHANNEL`, `HARBOR_BUILD_COMMIT`, `HARBOR_BUILD_NUMBER`) at compile time via `build.rs` without altering `Cargo.toml` or Windows PE/MSI `ProductVersion`, and expose `harbor.exe -V` / `--version` (with optional `--json` outputting `version`, `display_version`, `channel`, `build_number`, and `commit`) so local auto-updaters can compare the installed binary directly against `manifest.json`.
   - Generate `SHA256SUMS.txt` with standard `<64-char lowercase hex>  <filename>` checksum lines for `harbor-nightly-windows-x64.msi` and `harbor-nightly-windows-x64-portable.zip`, consistent with `manifest.json`.
   - Release title and notes clearly surface the `nightly` channel, `display_version`, Cargo version, build number, and commit SHA.

3. **Same-version MSI in-place upgrades (`Harbor.wxs`):**
   - Enable `AllowSameVersionUpgrades="yes"` on `<MajorUpgrade>` in [Harbor.wxs](../../installer/windows/Harbor.wxs) so consecutive `nightly` MSIs built from the same Cargo `MAJOR.MINOR.PATCH` version upgrade in-place rather than being rejected or entering maintenance mode.
   - Preserve all [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md) invariants: selectable per-user and per-machine scopes, same-scope upgrade requirement, opposite-scope installation blocking, non-destructive preservation of `~/.harbor/config.toml`, embedded payload cabinet, and WiX MSI validation (`wix msi validate`).
   - Keep strict downgrades (installing a lower `MAJOR.MINOR.PATCH` over a higher one) blocked via `DowngradeErrorMessage`.

4. **Preservation of formal `v*` stable release pipeline and packaging invariants:**
   - [windows-release.yml](../../.github/workflows/windows-release.yml) remains triggered exclusively by `v*` tags with `cancel-in-progress: false`, runs the full [windows-quality-gates.yml](../../.github/workflows/windows-quality-gates.yml) suite, publishes versioned `harbor-<version>-windows-x64.msi` and `harbor-<version>-windows-x64-portable.zip`, and continues refusing to overwrite an existing published stable release.
   - [windows_package_version.ps1](../../scripts/packaging/windows_package_version.ps1) and [package_windows.ps1](../../scripts/packaging/package_windows.ps1) continue enforcing stable `MAJOR.MINOR.PATCH` Cargo versions, exact `-ReleaseTag` matching for `v*` tags, static-CRT PE import verification for `harbor.exe` and `harbor-server.exe` ([ADR 0058](../adr/0058-release-only-static-crt.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)), and pinned ConPTY runtime hash checks ([ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)).

5. **Bilingual public release documentation synchronization ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)):**
   - Update [docs/app/releases.md](../../docs/app/releases.md) and [docs/zh-CN/app/releases.md](../../docs/zh-CN/app/releases.md) together to document the rolling `nightly` pre-release channel, fixed asset filenames, `manifest.json` / `SHA256SUMS.txt`, and same-version MSI upgrade support while keeping `check_docs.py` passing.

## Solution

Add a dedicated `.github/workflows/windows-prerelease.yml` workflow separate from [windows-release.yml](../../.github/workflows/windows-release.yml) so stable `v*` releases and the PR-required `quality` status check in [windows-quality-gates.yml](../../.github/workflows/windows-quality-gates.yml) remain isolated and unchanged. The nightly workflow runs the `quick` checks and the static-CRT x64 packaging lane via [package_windows.ps1](../../scripts/packaging/package_windows.ps1) (without passing a `v*` `-ReleaseTag`) and exercises [test_package_windows.ps1](../../scripts/tests/test_package_windows.ps1).

The publish job downloads the checked package artifact, stages/renames the MSI and Portable ZIP to the fixed `harbor-nightly-windows-x64.*` filenames, generates `manifest.json` and `SHA256SUMS.txt` from the staged files, force-updates the `nightly` tag to the built `main` commit SHA, creates or updates the `nightly` GitHub Pre-release (`prerelease: true`, `latest: false`), uploads the four contract assets, and deletes any stale or unexpected assets from the release. Enabling `AllowSameVersionUpgrades="yes"` in [Harbor.wxs](../../installer/windows/Harbor.wxs) allows consecutive nightly MSIs sharing a Cargo `MAJOR.MINOR.PATCH` version to upgrade in-place while retaining scope isolation and downgrade protection.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Trigger & concurrency | `main` push / `workflow_dispatch` -> `.github/workflows/windows-prerelease.yml` | Code push to `main` (not matching `paths-ignore`) or manual dispatch | Single in-flight build per workflow group with superseded runs cancelled |
| Packaging & MSI authoring | Nightly CI workflow -> `scripts/packaging/package_windows.ps1` & `installer/windows/Harbor.wxs` | Clean `main` checkout with stable `MAJOR.MINOR.PATCH` Cargo version | Validated static-CRT x64 MSI (with `AllowSameVersionUpgrades="yes"`) and Portable ZIP |
| Release publication | Nightly publish job -> GitHub Releases API (`nightly` tag) | Built MSI, Portable ZIP, `manifest.json`, `SHA256SUMS.txt`, and built commit SHA | Rolling `nightly` Pre-release (`prerelease: true`, never `latest`) pointing to the commit with only the 4 contract assets |
| Consumer update contract | `nightly` GitHub Release -> Local auto-update consumers | HTTPS GET on fixed `nightly` asset URLs | Version-independent MSI/ZIP download URLs plus `manifest.json` (`schema_version: 1`) and `SHA256SUMS.txt` for commit/hash verification |

## End-to-End Tests

### Code merge to `main` updates rolling `nightly` pre-release
- **Given:** A change outside doc-only paths is merged into `main`.
- **When:** `.github/workflows/windows-prerelease.yml` runs to completion.
- **Then:** The `nightly` tag points to the merged commit SHA, the GitHub Release is marked `prerelease: true` and not `latest`, exactly the four contract assets (`harbor-nightly-windows-x64.msi`, `harbor-nightly-windows-x64-portable.zip`, `manifest.json`, `SHA256SUMS.txt`) are present, and SHA-256 digests in both `manifest.json` and `SHA256SUMS.txt` match the downloaded MSI and ZIP files.

### Doc-only push skips automatic build; manual dispatch overrides
- **Given:** A commit changing only files under `docs/**`, `.grimoire/**`, `draft/**`, or `**/*.md` is pushed to `main`.
- **When:** Push events are evaluated, and later a maintainer triggers `workflow_dispatch` on `main`.
- **Then:** The doc-only push does not start an automatic nightly build, while `workflow_dispatch` runs and refreshes the `nightly` pre-release.

### Rapid pushes supersede stale builds
- **Given:** Commit A on `main` starts an in-flight nightly build.
- **When:** Commit B (also outside `paths-ignore`) is pushed to `main` before Commit A finishes.
- **Then:** Commit A's workflow run is cancelled by the concurrency group, and Commit B completes and publishes the `nightly` pre-release pointing to Commit B.

### Same-version MSI in-place upgrade preserves scope and config
- **Given:** A Windows host with Harbor installed from a `nightly` MSI in either per-user or per-machine scope and a customized `~/.harbor/config.toml`.
- **When:** A newer `nightly` MSI built from the same Cargo `MAJOR.MINOR.PATCH` version is installed in the same scope; separately, an opposite-scope install and a strictly lower `MAJOR.MINOR.PATCH` downgrade are attempted.
- **Then:** The same-scope same-version MSI upgrades in-place without modifying `~/.harbor/config.toml`, the opposite-scope install remains blocked, and the strict downgrade remains blocked with `DowngradeErrorMessage`.

### Formal `v*` stable release remains unaffected
- **Given:** A stable `vX.Y.Z` tag matching `Cargo.toml` is pushed after one or more `nightly` pre-releases exist.
- **When:** [windows-release.yml](../../.github/workflows/windows-release.yml) executes.
- **Then:** It runs the full [windows-quality-gates.yml](../../.github/workflows/windows-quality-gates.yml) suite, publishes versioned `harbor-X.Y.Z-windows-x64.msi` and `harbor-X.Y.Z-windows-x64-portable.zip`, keeps refusing to overwrite an already-published stable release, and the `nightly` pre-release never replaces the stable `latest` release.

### Cargo version bump leaves no stale assets
- **Given:** An existing `nightly` pre-release built at version `0.2.0`.
- **When:** `Cargo.toml` is bumped to `0.3.0` on `main` and the nightly workflow completes.
- **Then:** `manifest.json` reports `"version": "0.3.0"`, the four fixed filenames remain unchanged, and zero stale versioned or superseded assets remain on the `nightly` release.

## Decisions

- **Choice:** Trigger pre-releases automatically on `push` to `main` plus `workflow_dispatch`, rather than maintaining a separate `release` branch or running only on a schedule.
  - **Reason/source:** Confirmed by user (2026-12-25) to avoid extra branch-sync overhead while allowing on-demand rebuilds.
- **Choice:** Publish a single rolling GitHub Pre-release on the fixed tag `nightly` with fixed asset filenames (`harbor-nightly-windows-x64.msi`, `harbor-nightly-windows-x64-portable.zip`, `manifest.json`, `SHA256SUMS.txt`).
  - **Reason/source:** Confirmed by user (2026-12-25) to give local auto-update consumers stable URLs across Cargo version bumps without accumulating historical pre-release tags or leaving stale assets.
- **Choice:** Ship both MSI and Portable ZIP in `nightly` and enable `AllowSameVersionUpgrades="yes"` in [Harbor.wxs](../../installer/windows/Harbor.wxs) instead of zip-only pre-releases or synthetic CI version numbers.
  - **Reason/source:** Confirmed by user (2026-12-25) so both formats can auto-update between formal `v*` releases while keeping `Cargo.toml` and [windows_package_version.ps1](../../scripts/packaging/windows_package_version.ps1) strict stable `MAJOR.MINOR.PATCH` rules intact.
- **Choice:** Run only `quick` + `package` lanes on `main` pushes rather than repeating full PR quality gates.
  - **Reason/source:** Confirmed by user (2026-12-25); PRs targeting `main` already pass the full `quality` gate in [windows-quality-gates.yml](../../.github/workflows/windows-quality-gates.yml).
- **Choice:** Limit this work to CI packaging and rolling `nightly` pre-release publication with a consumer-ready manifest/checksum contract.
  - **Reason/source:** Confirmed by user (2026-12-25); local updater scripts and in-app auto-updating are separate follow-up work.
- **Choice (explicit assumption):** Use `paths-ignore` covering `docs/**`, `.grimoire/**`, `draft/**`, and `**/*.md` for `push` to `main`.
  - **Reason/source:** Low-risk reversible default matching the user's choice to skip doc-only builds while still building code, workflow, packaging, and installer changes.
- **Choice (explicit assumption):** Use `schema_version: 1` and the `manifest.json` field set specified in Requirement 2 (`channel`, `tag`, `version`, `display_version`, `build_number`, `commit`, `published_at`, `run_url`, and `assets.{msi,portable_zip}.{name,sha256,size,download_url}`).
  - **Reason/source:** Low-risk reversible schema providing commit/hash/size/URL provenance needed by future local or in-app updaters.
- **Choice (explicit assumption):** Implement nightly publishing in a separate workflow file (`.github/workflows/windows-prerelease.yml`) rather than adding branches to [windows-release.yml](../../.github/workflows/windows-release.yml).
  - **Reason/source:** Keeps the immutable `v*` release workflow isolated with `cancel-in-progress: false` and leaves the PR-required `quality` check name untouched.

## Test Plan

- **Local verification:**
  - Run `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (verifies formatting, `check_docs.py` bilingual parity, `check_layout.py`, and version/fixture lockfile checks).
  - Run [test_package_windows.ps1](../../scripts/tests/test_package_windows.ps1) against a packaged release build and MSI, verifying WiX 5.0.2 `wix msi validate` behavior with `AllowSameVersionUpgrades="yes"` (including confirming whether ICE61 emits a warning or error and ensuring strict validation still passes).
  - Add/run unit tests covering `manifest.json` and `SHA256SUMS.txt` generation (lowercase 64-character hex digests, exact byte sizes, `schema_version: 1`, and fixed filenames).
- **Live CI verification:**
  - Trigger `workflow_dispatch` on `main` and confirm all jobs succeed without changing the PR-required `quality` check.
  - Inspect the published `nightly` GitHub Release to confirm `prerelease: true`, `latest` unchanged, tag pointing to the built commit SHA, and exactly the 4 contract assets present.
  - Download all 4 assets and verify that `manifest.json` and `SHA256SUMS.txt` hashes match the actual MSI and Portable ZIP bytes.
  - Smoke-test installing a newer `nightly` MSI over an existing same-scope installation with the same Cargo `MAJOR.MINOR.PATCH` version on Windows.

## Out of Scope

- Local PowerShell auto-update script under `scripts/`.
- In-app Harbor auto-updater UI, background polling, or self-restart update orchestration.
- Code signing / SmartScreen reputation or native ARM64 / x86 application builds.
- Immutable per-commit pre-release history or maintaining a separate `release` branch.
- Persisting ADR or `CONTEXT.md` updates in `.grimoire/adr/` or `.grimoire/CONTEXT.md` (deferred; not authorized in this refine session).

## Future Evolution

- Future local update scripts or an in-app Harbor auto-updater can poll `https://github.com/<owner>/<repo>/releases/download/nightly/manifest.json`, compare `commit` against the installed build, and verify `sha256` before invoking a same-scope MSI upgrade or portable ZIP replacement.
- `schema_version` enables backward-compatible manifest evolution if additional release channels, delta metadata, or code-signing signatures are introduced later.
