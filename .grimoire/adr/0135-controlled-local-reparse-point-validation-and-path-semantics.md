# Controlled Local Reparse-Point Validation and Path Semantics

**Status:** Active
**Date:** 2026-12-23
**Applies to:** `crates/harbor-pty/src/local_directory.rs`, `crates/harbor-server/src/workspace/groups.rs`
**Enforced by:** `crates/harbor-pty/src/tests.rs`, `crates/harbor-server/src/workspace/tests.rs`
**Revisit when:** Windows CWD path validation reverts to blanket reparse rejection or state files relax reparse rejection.
**Extends:** [ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](./0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0132](./0132-opt-in-workspace-layout-and-session-restoration.md).
**Note (2026-12-30):** Hover-merge (`GroupActionDto::CreateFromTabs`) moved from `workspace/topology.rs` into `crates/harbor-server/src/workspace/groups.rs` with unchanged logical vs. canonical path semantics.

## Context

GitHub Issue [#311](https://github.com/wangjq4214/harbor/issues/311) (parent epic [#302](https://github.com/wangjq4214/harbor/issues/302), split out from Draft PR [#303](https://github.com/wangjq4214/harbor/pull/303) commit `bd55a136fb07063554271c4751d18dbee5fbbbee`) decouples controlled local reparse-point support for `OSC 7` / `OSC 9;9` working-directory inheritance from Issue [#291](https://github.com/wangjq4214/harbor/issues/291)'s explicit non-goal ([ADR 0128](./0128-osc99-working-directory-and-active-pane-inheritance.md)).

Three concrete gaps required a dedicated decision before implementation:

1. **Blanket reparse rejection blocks legitimate local directories:** `harbor_pty::local_directory::inspect_local_directory` rejects `FILE_ATTRIBUTE_REPARSE_POINT` via `FILE_FLAG_OPEN_REPARSE_POINT`, blocking OneDrive cloud placeholders, local junctions, and local symlinks even when their targets remain strictly on local DOS volumes.
2. **TOCTOU window in `bd55a136`:** The draft implementation in `bd55a136` opened a `probe` handle to compute `final_path`, called `drop(probe_owned)`, reopened `final_path` component-by-component without `FILE_FLAG_OPEN_REPARSE_POINT`, and discarded `resolve_verified_local_final_path(handle)?` instead of verifying that the final pinned handle still matched the validated `final_path`.
3. **Canonical vs. logical path impact on callers:** Replacing the returned `LocalDirectory` path unconditionally with the canonical physical target changes user-visible directory naming in hover-merge (`GroupActionDto::CreateFromTabs` in `crates/harbor-server/src/workspace/topology.rs`) and `cwd` values persisted/compared for `workspace-state.json` ([ADR 0132](./0132-opt-in-workspace-layout-and-session-restoration.md)).

State-file security remains a separate boundary: `resume-records.json` DACL protection and strict reparse-point rejection under [ADR 0133](./0133-osc7577-program-resume-protocol-and-trust-policy.md) are **unchanged** by this decision.

## Decision

1. **Allow controlled local reparse points verified on local DOS volumes:**
   - During `harbor_pty::local_directory` / `inspect_local_directory` validation on Windows, follow local reparse points (OneDrive cloud placeholders, local junctions, local symlinks) provided `GetFinalPathNameByHandleW` with `VOLUME_NAME_DOS | FILE_NAME_NORMALIZED` yields a valid `\\?\<Drive>:\...` DOS path (never `\\?\UNC\...`, `\\?\Volume{...}`, or `\\?\PIPE\...`).
   - Verify the resolved target's root drive via `GetDriveTypeW` is a local non-mapped drive (`2 | 3 | 5 | 6`), and verify every canonical ancestor also resolves to a verified local DOS directory.
   - On non-Windows platforms, canonicalize the path and verify `is_dir()`.

2. **Eliminate the TOCTOU directory-swap window:**
   - Keep the initial `probe` handle open while descending and pinning each canonical ancestor handle without write/delete sharing (`FILE_SHARE_READ`).
   - Never discard `resolve_verified_local_final_path(handle)?`. Verify that the final pinned handle matches the initially validated `final_path` **and** that its `BY_HANDLE_FILE_INFORMATION` identity (`dwVolumeSerialNumber`, `nFileIndexHigh`, `nFileIndexLow`) matches `probe`. Reject if any component swap or path mismatch is detected.

3. **Distinguish canonical and logical paths on `LocalDirectory`:**
   - Retain and expose **both** the verified `canonical_path` (used for safe child-process `spawn` `lpCurrentDirectory` pinning so resolution cannot drift) and `logical_path` (the validated pre-canonicalization local path, used where user-facing directory naming or display matters, such as `CreateFromTabs` hover-merge group naming).

4. **Preserve all existing host path rejections:**
   - Continue rejecting remote hostnames (including `wsl.localhost` as a Win32 local directory), UNC/network shares, mapped network drives, Win32 device/extended paths, `.`/`..` traversal segments, forbidden characters, trailing dots/spaces, control characters, and non-directory targets.

## Alternatives Rejected

- **Retaining blanket reparse-point rejection for CWD inheritance:** Rejected because it blocks legitimate OneDrive-synced folders, local junctions, and local symlinks on Windows.
- **Returning only `canonical_path` without retaining `logical_path`:** Rejected because it causes `CreateFromTabs` hover-merge to name groups after underlying physical storage targets rather than the user-facing logical directory name.

## Consequences

- `OSC 7` and `OSC 9;9` local directory inheritance supports OneDrive, local junctions, and local symlinks without introducing a directory-swap TOCTOU window or weakening remote/UNC/mapped-drive protections.
- `LocalDirectory` callers must explicitly choose between canonical spawn pinning and logical display/naming paths.
- `OSC 7577` `resume-records.json` persistence continues to strictly reject reparse points ([ADR 0133](./0133-osc7577-program-resume-protocol-and-trust-policy.md)).
- Delivered on its own dedicated branch and PR scoped to [#311](https://github.com/wangjq4214/harbor/issues/311), separate from [#310](https://github.com/wangjq4214/harbor/issues/310) and [#312](https://github.com/wangjq4214/harbor/issues/312).
