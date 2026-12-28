# OSC 9;9 Working Directory Reporting and Active-Pane Path Inheritance

**Status:** Active
**Date:** 2026-12-21
**Applies to:** `crates/harbor-terminal/src/parser/osc9.rs`, `crates/harbor-server/src/workspace/session.rs`, `crates/harbor-server/src/workspace.rs`
**Enforced by:** `crates/harbor-terminal/src/parser/osc_action_tests.rs`, `crates/harbor-server/src/workspace/tests.rs`
**Revisit when:** OSC 9;9 fallback rules change or active-pane CWD loses precedence over [shell].directory on splits and same-group new tabs.
**Extends:** [ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md), [ADR 0122](./0122-home-directory-launch-fallback-and-tilde-expansion.md), [ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0127](./0127-agent-progress-status-notifications-and-attention-navigation.md).
**Extended by:** [ADR 0135](./0135-controlled-local-reparse-point-validation-and-path-semantics.md) (controlled local reparse-point validation, TOCTOU-safe handle verification, and logical-vs-canonical path distinction); [ADR 0136](./0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md) (profile-aware split inheritance, WSL `--cd`/`OSC 7` local-host/allowlisted WSL UNC support, Git Bash `/c/...` symmetry, and `group.default_directory > initial_directory` precedence).

## Context

GitHub Issue [#291](https://github.com/wangjq4214/harbor/issues/291) (parent tracker `#275`) addresses three gaps in Harbor's working-directory inheritance workflow:

1. **Missing `OSC 9;9` support:** `crates/harbor-terminal/src/parser/osc.rs` parses `OSC 7` (`file://...`) into `WorkingDirectoryMetadata`, but does not parse `OSC 9;9` (`ESC ] 9 ; 9 ; <path> BEL/ST`), which is the standard working-directory reporting sequence emitted by Windows Terminal, ConEmu, Starship, Oh My Posh, and many Windows prompts/shells.
2. **`[shell].directory` blocks split-pane inheritance:** Under [ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md) and [ADR 0122](./0122-home-directory-launch-fallback-and-tilde-expansion.md), `resolve_split_command` in `crates/harbor-server/src/workspace/session.rs` only inherits the active pane's working directory when `[shell].directory` is unset. Users who configure a default `[shell].directory` lose split-pane path inheritance and fall back to `[shell].directory`.
3. **In-group new tabs ignore active-pane CWD:** Under [ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md), `shell_command_for_group` in `crates/harbor-server/src/workspace.rs` only checks `group.default_directory` and `[shell].directory`, ignoring the active pane's reported working directory.

During refinement, two alternatives for same-group new-tab precedence were considered and rejected:
- Keeping `group.default_directory` ahead of active-pane CWD (letting active-pane CWD only outrank `[shell].directory`). Rejected because users working inside subdirectories of an active tab in a group expect a new tab opened from that active pane to inherit its current directory.
- Splitting precedence by entry point (`Ctrl+T` prioritizing active-pane CWD vs. group `+` prioritizing `group.default_directory`). Rejected in favor of one consistent rule scoped by whether the active tab belongs to the target group.

## Decision

1. **Bounded `OSC 9;9` parsing strictly reserved in `osc9`:**
   - Parse `OSC 9;9;<path>` (`BEL` / `ST` terminated) alongside `OSC 7` into the same platform-neutral `WorkingDirectoryMetadata { host: Option<String>, path: String }` and `TerminalOutputEvent::WorkingDirectoryChanged` / `WorkingDirectoryReset`.
   - Strictly reserve `9` and `9;...` inside `crates/harbor-terminal/src/parser/osc9.rs` (matching `4` / `4;...` for `OSC 9;4` progress, extending [ADR 0127](./0127-agent-progress-status-notifications-and-attention-navigation.md)): malformed, oversized (`> 2048` bytes), control-character (C0/DEL/C1), invalid UTF-8, unmatched/embedded-quote, relative, drive-relative (`C:foo`), UNC (`\\server\share`, `//server/share`), or Win32 device/extended (`\\?\...`, `\\.\...`) payloads are consume-ignored and **never** fall back to `OSC 9` notifications.
   - Accept unquoted and outer-double-quoted Windows drive-letter paths (raw UTF-8, no percent-decoding, preserving semicolons inside paths), normalizing `\` to `/` and prefixing `/` (e.g. `C:\Users\Alice` → `/C:/Users/Alice`, `C:\` → `/C:/`) with `host: None`. Accept POSIX absolute paths (`/home/alice`, rejecting `//...`) as `WorkingDirectoryMetadata { host: None, path }`.
   - Empty path `OSC 9;9;` emits `WorkingDirectoryReset` (matching `OSC 7;`); bare `OSC 9;9` without a second semicolon is consume-ignored.
   - `OSC 9;9` and `OSC 7` share session-level `working_directory` (last valid report wins; malformed reports preserve prior valid state; `RIS` resets).
   - Reuse `harbor_pty::local_directory(meta.host(), meta.path())` ([ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md)) to enforce OS-identity local host checks, local drive type (`GetDriveTypeW`), forbidden-char / `.` / `..` / trailing-dot-space rejection, and `FILE_FLAG_OPEN_REPARSE_POINT` ancestor handle pinning held alive across `spawn_session`.

2. **Split-pane inheritance prioritizes active-pane CWD (amending ADR 0119 and ADR 0122):**
   - Splitting a pane in the same tab (`resolve_split_command` / `SplitHorizontal` / `SplitVertical`) resolves its working directory in order:
     `source/active pane validated local CWD (OSC 9;9 / OSC 7)` → `owning tab group's default_directory (if in a group)` → `[shell].directory` → `user home ~` → `harbor-server inherited process current_dir()`.
   - Active-pane CWD takes precedence **even when `[shell].directory` is configured**.

3. **Same-group new-tab inheritance prioritizes active-pane CWD (amending ADR 0123):**
   - Creating a new tab in the same tab group (`TabActionDto::New` while the active tab is in a group, or `TabActionDto::NewInGroup(gid)` when the active tab already belongs to `gid`) resolves in order:
     `active pane validated local CWD (OSC 9;9 / OSC 7)` → `group.default_directory` → `[shell].directory` → `user home ~` → `harbor-server inherited process current_dir()`.
   - When creating a new tab in a **different** or **empty** group (e.g. clicking `+` on a non-active group), do **not** inherit another group's active-pane CWD; resolve `group.default_directory` → `[shell].directory` → `~` → `process current_dir()`.
   - Missing, unusable, or untrusted terminal CWD silently falls through to the next tier. If no valid CWD applies and the owning/target group explicitly configures an invalid or missing `group.default_directory`, fail visibly per [ADR 0123](./0123-vertical-tab-groups-directory-inheritance-and-persistence.md) rather than silently falling through to `[shell].directory`.

4. **Unchanged boundaries:**
   - Ungrouped `NewTab` (`Ctrl+T` when the active tab is ungrouped) retains `[shell].directory` → `~` → `process current_dir()`.
   - Named Session Profiles (`resolve_profile_launch`) and hover-merge (`CreateFromTabs`) keep their existing precedence (`explicit launch dir → profile.directory → target group default_directory → source/active pane CWD → ~ → process current_dir()`), automatically gaining `OSC 9;9` via shared `WorkingDirectoryMetadata`.
   - Do not automatically rewrite user PowerShell/bash profile files on disk or require `scripts/shell/harbor-project.ps1`.
   - No `harbor-ipc` protocol version bump is required because CWD tracking and launch resolution remain server-authoritative in `harbor-server`.

## Consequences

- Standard Windows prompts emitting `OSC 9;9` (and shells emitting `OSC 7`) inherit working directories reliably on splits and same-group new tabs without invasive prompt/startup scripts.
- Configured `[shell].directory` serves as the default launch directory for ungrouped new tabs and as a fallback when no usable pane CWD or group directory applies, rather than overriding active-pane context.
- Remote, UNC, device, mapped-drive, traversal, and reparse-point safety guarantees from [ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md) remain intact.
- Existing `harbor-server` workspace tests asserting `[shell].directory > OSC 7` on splits and `docs/` (`vt.md`, `security.md`, `configuration.md` and `zh-CN/` counterparts) must be updated when implementing.
