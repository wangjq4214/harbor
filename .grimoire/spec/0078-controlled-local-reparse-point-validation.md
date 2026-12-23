# Controlled Local Reparse-Point Validation and Path Semantics

**Spec ID:** 0078
**Status:** Implemented
**Date:** 2026-12-23
**Sources:** GitHub Issues [#302](https://github.com/wangjq4214/harbor/issues/302) and [#311](https://github.com/wangjq4214/harbor/issues/311), Draft PR [#303](https://github.com/wangjq4214/harbor/pull/303) commit `bd55a136fb07063554271c4751d18dbee5fbbbee`, [ADR 0135](../adr/0135-controlled-local-reparse-point-validation-and-path-semantics.md), [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md), [ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md); affected surfaces: `crates/harbor-pty/src/local_directory.rs`, `crates/harbor-server/src/workspace/topology.rs`, `crates/harbor-server/src/workspace.rs`, `crates/harbor-server/src/workspace/session.rs`, `crates/harbor-server/src/workspace/restore.rs`, `crates/harbor-server/src/profile_save.rs`, `crates/harbor-server/src/workspace/tests.rs`, `docs/app/configuration.md`, `docs/terminal/vt.md`, `docs/terminal/security.md`, and `docs/zh-CN/` mirrors.

## Requirements

1. **Controlled local reparse-point acceptance:**
   - On Windows, `harbor_pty::local_directory` and `harbor_pty::inspect_local_directory` follow local reparse points (OneDrive cloud placeholders, local junctions, and local symlinks) when resolving `OSC 7` / `OSC 9;9` local directories.
   - `GetFinalPathNameByHandleW` with `VOLUME_NAME_DOS | FILE_NAME_NORMALIZED` must yield a valid `\\?\<Drive>:\...` DOS path (rejecting `\\?\UNC\...`, `\\?\Volume{...}`, `\\?\PIPE\...`, and non-DOS forms).
   - `GetDriveTypeW` on the resolved target's root drive and every canonical ancestor must confirm a local non-mapped drive (`2 | 3 | 5 | 6`), and every canonical ancestor must be a directory.
   - On non-Windows platforms, `inspect_local_directory` canonicalizes the path and verifies `is_dir()`.

2. **TOCTOU elimination in `inspect_local_directory`:**
   - Do **not** drop the initial `probe` handle before descending and pinning canonical ancestors.
   - Open and retain each canonical ancestor handle without write/delete sharing (`FILE_SHARE_READ`) so directory components cannot be swapped during descent or `spawn`.
   - Never discard `resolve_verified_local_final_path(handle)?`. Verify that the final pinned handle resolves to the exact previously validated `final_path` **and** shares the same `BY_HANDLE_FILE_INFORMATION` identity (`dwVolumeSerialNumber`, `nFileIndexHigh`, `nFileIndexLow`) as `probe` before returning `LocalDirectory`.

3. **Dual canonical vs. logical path exposure on `LocalDirectory`:**
   - Expose **both** the verified `canonical_path` (for safe process `spawn` `lpCurrentDirectory` pinning so resolution cannot drift) and `logical_path` (the validated pre-canonicalization local path).
   - Callers whose behavior depends on user-facing naming or display—specifically `GroupActionDto::CreateFromTabs` hover-merge group naming in `crates/harbor-server/src/workspace/topology.rs`—use `logical_path` rather than exposing underlying physical storage targets.
   - Explicitly review and keep `workspace-state.json` CWD persistence/comparison (`crates/harbor-server/src/workspace.rs`, `crates/harbor-server/src/workspace/session.rs`, `crates/harbor-server/src/workspace/restore.rs`) and `profile_save.rs` consistent with the dual-path contract.

4. **Preserved rejection invariants:**
   - Reject remote hostnames (including `wsl.localhost` as a Win32 local directory), UNC/network shares, mapped network drives, Win32 device/extended paths, `.` / `..` traversal segments, forbidden characters, trailing dots/spaces, control characters, missing targets, and non-directory targets.
   - Keep `OSC 7577` `resume-records.json` reparse-point rejection strictly unchanged ([ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md)).

5. **Scoped bilingual documentation:**
   - Update `docs/app/configuration.md`, `docs/terminal/vt.md`, `docs/terminal/security.md`, and their `docs/zh-CN/` mirrors strictly for controlled local reparse-point policy and path semantics, keeping a clear distinction from `OSC 7577` `resume-records.json` reparse rejection ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)).

6. **Delivery isolation:**
   - Ship on its own dedicated branch and PR scoped strictly to [#311](https://github.com/wangjq4214/harbor/issues/311), independent of [#310](https://github.com/wangjq4214/harbor/issues/310) and [#312](https://github.com/wangjq4214/harbor/issues/312).

## Solution

Replace `bd55a136`'s drop-and-reopen loop in `crates/harbor-pty/src/local_directory.rs` with handle-verified canonicalization while retaining both `logical_path` and `canonical_path` on `LocalDirectory`. Update `harbor-server` callers to consume the appropriate path role (canonical for spawn `lpCurrentDirectory`, logical for user-facing naming/display).

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Local directory validator (`harbor_pty::local_directory`) | `crates/harbor-pty/src/local_directory.rs` → `harbor-server` | `(host, path)` from `OSC 7` / `OSC 9;9` or native `PathBuf` | `Option<LocalDirectory>` with pinned ancestor handles, TOCTOU-verified `canonical_path` (local DOS volume), and validated `logical_path` |
| Spawn directory binding | `harbor-server` (`session.rs`, `workspace.rs`, `restore.rs`) → `harbor-pty` | `LocalDirectory` held alive across `spawn_shell` | Verified `canonical_path` passed to child process creation while pinned handles stay open |
| User-facing naming/display | `harbor-server` (`topology.rs` `CreateFromTabs`, `workspace.rs` / `session.rs` CWD tracking) | `LocalDirectory` | `logical_path` for hover-merge group naming and user-facing directory display |

## End-to-End Tests

### Local junction / OneDrive directory inheritance with preserved logical group name
- **Given:** A local directory `target` on a local DOS volume and a Windows junction `junction_link` pointing to `target`.
- **When:** A terminal reports `OSC 9;9;<junction_link>` (or `OSC 7`), and the user (a) splits the pane and (b) hover-merges (`CreateFromTabs`) the tab with another ungrouped tab.
- **Then:** `local_directory` accepts the junction, verifies the canonical target stays on a local DOS volume, pins the target and ancestors with matching handle identity, passes the canonical path to the split spawn, and infers the hover-merge group name from `junction_link`'s logical name rather than `target`.

### Reparse target pointing outside local DOS volumes is rejected
- **Given:** A directory or final path resolving to `\\?\UNC\...`, `\\?\Volume{...}`, `\\?\PIPE\...`, a mapped network drive, a nonexistent path, or a regular file.
- **When:** `local_directory` / `strip_and_validate_dos_final_path` inspects the path.
- **Then:** Validation returns `None` and inheritance falls through to the next directory tier.

### Directory-swap mismatch is rejected (TOCTOU guard)
- **Given:** `inspect_local_directory` holds `probe` open while pinning canonical ancestors for `final_path`.
- **When:** The final pinned handle's resolved final path or `(dwVolumeSerialNumber, nFileIndexHigh, nFileIndexLow)` differs from `probe` / `final_path`.
- **Then:** `inspect_local_directory` returns `None` without returning a mismatched `LocalDirectory`.

## Decisions

- **Choice:** Allow controlled local reparse points (OneDrive, local junctions, local symlinks) while keeping `resume-records.json` reparse rejection unchanged.
- **Reason/source:** Settled in `grimoire-refine` (2026-12-23); [ADR 0135](../adr/0135-controlled-local-reparse-point-validation-and-path-semantics.md), [ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md).
- **Choice:** Keep `probe` open and verify both `GetFinalPathNameByHandleW` and `BY_HANDLE_FILE_INFORMATION` (`dwVolumeSerialNumber`, `nFileIndexHigh`, `nFileIndexLow`) on the final pinned handle.
- **Reason/source:** Fixes the TOCTOU review finding in `#302` / `#311` (`bd55a136` discarded `resolve_verified_local_final_path(handle)?` after dropping `probe_owned`); [ADR 0135](../adr/0135-controlled-local-reparse-point-validation-and-path-semantics.md).
- **Choice:** Expose both `canonical_path` and `logical_path` on `LocalDirectory`.
- **Reason/source:** Prevents `CreateFromTabs` hover-merge naming from silently switching to physical target names; [ADR 0135](../adr/0135-controlled-local-reparse-point-validation-and-path-semantics.md).

## Test Plan

- Unit tests in `crates/harbor-pty/src/local_directory.rs`:
  - `strip_and_validate_dos_final_path` accepts `\\?\C:\...` and rejects `\\?\UNC\...`, `\\?\UNC\wsl.localhost\...`, `\\server\share`, `\\?\Volume{...}`, `\\?\PIPE\...`, relative, and empty paths.
  - Local junction pointing to a valid local directory succeeds, exposes both canonical target path and logical junction path, and keeps pinned handles matching `probe`.
  - Local junction pointing to a nonexistent target or regular file is rejected.
  - Remote hostname, UNC, traversal, forbidden characters, and `wsl.localhost` are rejected.
- Workspace tests in `crates/harbor-server/src/workspace/tests.rs`:
  - Existing `OSC 7` / `OSC 9;9` inheritance, profile launch, and `CreateFromTabs` tests reflect the canonical-vs-logical contract.
- Repository gates: `pwsh -NoProfile -File scripts/dev/check_quick.ps1` and `cargo test --workspace`.

## Out of Scope

- `TERM_PROGRAM` / `TERM_PROGRAM_VERSION` child environment injection (tracked under [#310](https://github.com/wangjq4214/harbor/issues/310)).
- Source-shell split inheritance, WSL `--cd` / `OSC 7` host handling, `OSC 9;9` WSL UNC allowlist, and Git Bash `/c/...` translation (tracked under [#312](https://github.com/wangjq4214/harbor/issues/312) / Spec 0079).
- Relaxing reparse-point rejection for `resume-records.json` or other state files ([ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md)).
