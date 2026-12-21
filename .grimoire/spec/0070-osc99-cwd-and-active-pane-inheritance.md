# OSC 9;9 / OSC 7 Working-Directory Reporting and Active-Pane Path Inheritance

**Spec ID:** 0070
**Status:** In Progress
**Date:** 2026-12-21
**Sources:** GitHub Issue [#291](https://github.com/wangjq4214/harbor/issues/291) (parent tracker `#275`), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0122](../adr/0122-home-directory-launch-fallback-and-tilde-expansion.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md), [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md)

## Requirements

- **Bounded `OSC 9;9` parsing and strict reservation (`harbor-terminal`):**
  - Parse `OSC 9;9;<path>` (`BEL` / `ST` terminated) alongside `OSC 7` (`file://...`) into the same platform-neutral `WorkingDirectoryMetadata { host: Option<String>, path: String }` and `TerminalOutputEvent::WorkingDirectoryChanged` / `WorkingDirectoryReset`.
  - Strictly reserve `9` and `9;...` inside `crates/harbor-terminal/src/parser/osc9.rs` (matching `4` / `4;...` for `OSC 9;4` progress): malformed, oversized (`> 2048` bytes), control-character (C0/DEL/C1), invalid UTF-8, unmatched/embedded-quote, relative, drive-relative (`C:foo`), UNC (`\\server\share`, `//server/share`), or Win32 device/extended (`\\?\...`, `\\.\...`) payloads are consume-ignored and **never** fall back to `OSC 9` notifications.
  - Accept unquoted (`C:\Users\Alice`, `C:/Users/Alice`, `C:\`, `C:/`) and outer-double-quoted (`"C:\Program Files\My App"`, `"C:/My Repo"`) Windows drive-letter paths as raw UTF-8 (**no** percent-decoding, preserving semicolons inside paths), normalizing `\` to `/` and prefixing `/` (e.g., `C:\Users\Alice` → `/C:/Users/Alice`, `C:\` → `/C:/`) with `host: None`.
  - Accept POSIX absolute paths (`/home/alice`, rejecting `//...`) as `WorkingDirectoryMetadata { host: None, path: "/home/alice" }` for platform-neutral parity with `OSC 7`.
  - Empty path `OSC 9;9;` emits `WorkingDirectoryReset` (matching `OSC 7;`); bare `OSC 9;9` without a second semicolon is consume-ignored (never a notification).
  - `OSC 9;9` and `OSC 7` share session-level `working_directory`: the last valid report wins, malformed reports preserve prior valid state, and `RIS` resets it.
- **Host-side local validation and handle pinning (`harbor-pty`):**
  - All inherited working directories from `OSC 9;9` and `OSC 7` pass through `harbor_pty::local_directory(meta.host(), meta.path())`, enforcing OS-identity local host check, local drive type (`GetDriveTypeW`), forbidden-char / `.` / `..` / trailing-dot-space rejection, and `FILE_FLAG_OPEN_REPARSE_POINT` ancestor handle pinning held alive across `spawn_session`.
- **Zero-interference shell ergonomics:**
  - Work natively with standard `OSC 9;9` and `OSC 7` emitters (Windows Terminal, ConEmu, Starship, Oh My Posh, pwsh/cmd/shells) without requiring `scripts/shell/harbor-project.ps1` or modifying user shell profile files on disk.
- **Server-authoritative directory inheritance precedence (`harbor-server`):**
  - **Splitting a pane in the same tab (`resolve_split_command` / `SplitHorizontal` / `SplitVertical`):**
    `source/active pane validated local CWD (OSC 9;9 / OSC 7)` → `owning tab group's default_directory (if in a group)` → `[shell].directory` → `user home ~` → `harbor-server inherited process current_dir()`.
    Active-pane CWD takes precedence **even when `[shell].directory` is configured**.
  - **Creating a new tab in the same tab group (`TabActionDto::New` while the active tab is in a group, or `TabActionDto::NewInGroup(gid)` when the active tab already belongs to `gid`):**
    `active pane validated local CWD (OSC 9;9 / OSC 7)` → `group.default_directory` → `[shell].directory` → `user home ~` → `harbor-server inherited process current_dir()`.
  - **Creating a new tab in a different or empty group (e.g., clicking `+` on a non-active group):**
    Do **not** inherit another group's active-pane CWD; resolve `group.default_directory` → `[shell].directory` → `user home ~` → `harbor-server inherited process current_dir()`.
  - **Ungrouped `NewTab` (`Ctrl+T` when the active tab is ungrouped):**
    Unchanged: `[shell].directory` → `user home ~` → `harbor-server inherited process current_dir()`.
  - **Named Session Profiles (`resolve_profile_launch`) & hover-merge (`CreateFromTabs`):**
    Precedence unchanged (`explicit launch dir → profile.directory → target group default_directory → source/active pane CWD → ~ → process current_dir()`), automatically gaining `OSC 9;9` via shared `WorkingDirectoryMetadata`.
  - **Failure semantics:**
    Missing, unusable, or untrusted terminal CWD silently falls through to the next precedence tier. If no valid CWD applies and an explicit `group.default_directory` is configured on the owning/target group but invalid or missing on disk, fail visibly per [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md) rather than silently falling through to `[shell].directory`.
- **Documentation & verification:**
  - Update `docs/terminal/vt.md`, `docs/terminal/security.md`, `docs/app/configuration.md`, and their `docs/zh-CN/` counterparts (`docs/zh-CN/terminal/vt.md`, `docs/zh-CN/terminal/security.md`, `docs/zh-CN/app/configuration.md`) to describe `OSC 9;9`, the `OSC 9` notification exclusion, and the updated split/tab-group directory precedence.

## Solution

Reuse Harbor's existing GPU-independent `WorkingDirectoryMetadata` pipeline ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)) by extending `crates/harbor-terminal/src/parser/osc9.rs` with a strictly reserved `9;9` parser branch that normalizes valid Windows/POSIX paths into the same `(host, path)` shape produced by `osc7.rs`. In `harbor-server` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)), keep CWD resolution and `LocalDirectory` handle pinning server-authoritative with no `harbor-ipc` protocol change, reordering split-pane and same-group new-tab launch precedence so validated active-pane CWD outranks `group.default_directory` and `[shell].directory` ([ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md)).

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| `OSC 9;9 / OSC 7` parser | `crates/harbor-terminal/src/parser/{osc.rs, osc9.rs, osc7.rs}` → `TerminalParser` | Raw bounded OSC `9` / `7` byte payloads (`BEL` / `ST` terminated) | `WorkingDirectoryMetadata { host: Option<String>, path: String }`, `WorkingDirectoryReset`, or consume-ignore for invalid `9;9` without falling back to `OSC 9` notifications |
| Host local-directory validation & pinning | `harbor-server` → `harbor_pty::local_directory` (`crates/harbor-pty/src/local_directory.rs`) | Untrusted `(meta.host(), meta.path())` pair | `Option<LocalDirectory>` verified local drive/host, free of traversal/UNC/device/forbidden-char/reparse points, pinning ancestor handles across `spawn_session` |
| Server workspace launch resolution | `crates/harbor-server/src/workspace/{mod.rs, session.rs, topology.rs}` | `source_session_id` / `active_tab` / target `group_id`, `settings.shell.directory`, `group.default_directory` | `Result<(ShellCommand, Option<LocalDirectory>)>` enforcing settled split, same-group, non-active/empty-group, ungrouped, and visible broken-group-dir semantics |
| Documentation & verification | `docs/terminal/{vt,security}.md`, `docs/app/configuration.md` + `docs/zh-CN/` counterparts | Delivered `OSC 9;9` grammar, bounds, notification exclusion, and precedence rules | Accurate EN/ZH reference docs verified by repo quick/doc checks |

## End-to-End Tests

### OSC 9;9 Windows quoted/unquoted paths, OSC 7 coexistence, and no notification fallback
- **Given:** A terminal session receiving `OSC 9;9` and `OSC 7` sequences across `BEL`/`ST` terminators and fragmented chunk boundaries.
- **When:** Valid unquoted Windows paths (`C:\Users\Alice`, `C:/repo`, `C:\`), outer-double-quoted paths containing spaces or semicolons (`"C:\Program Files\My;App"`), POSIX absolute paths (`/home/alice`), `OSC 7` updates, empty `OSC 9;9;`, `RIS`, bare `OSC 9;9`, malformed/oversized (`> 2048` bytes)/control-char/invalid-UTF-8/unmatched-quote/relative/drive-relative/UNC/device `OSC 9;9;...` payloads are fed.
- **Then:** Valid paths normalize into `WorkingDirectoryMetadata { host: None, path }`; last valid `OSC 9;9` or `OSC 7` report wins; `OSC 9;9;` and `RIS` emit `WorkingDirectoryReset`; malformed or bare `9;9` payloads are consume-ignored, preserve prior valid CWD, and never emit `TerminalOutputEvent::Notification`.

### Split-pane inheritance prioritizes active-pane CWD over `[shell].directory` and `group.default_directory`
- **Given:** An active pane inside a tab group (and another ungrouped pane) with `[shell].directory` and `group.default_directory` both configured to distinct directories.
- **When:** The source pane reports a valid local `OSC 9;9` or `OSC 7` directory and splits horizontally or vertically; then repeats with no/untrusted CWD, and finally with an invalid/missing `group.default_directory`.
- **Then:** With valid local CWD, the split inherits the source pane's directory even when `[shell].directory` and `group.default_directory` are set; with no/untrusted CWD, it falls back to `group.default_directory` → `[shell].directory` → `~`; if no valid CWD applies and `group.default_directory` is invalid/missing, split resolution fails visibly instead of silently using `[shell].directory`.

### In-group new-tab inheritance vs. empty/non-active groups vs. ungrouped `Ctrl+T`
- **Given:** Two tab groups (Group A containing the active tab with a valid reported CWD, Group B empty or inactive) and an ungrouped tab, with `[shell].directory` and both groups' `default_directory` configured.
- **When:** The user creates a new tab in Group A (`TabActionDto::New` or `TabActionDto::NewInGroup(A)`), creates a new tab in Group B (`TabActionDto::NewInGroup(B)`), and creates a new ungrouped tab (`TabActionDto::New` while ungrouped is active).
- **Then:** New tab in Group A inherits Group A's active pane CWD (outranking Group A's `default_directory` and `[shell].directory`); new tab in Group B ignores Group A's active pane CWD and uses Group B's `default_directory`; ungrouped `Ctrl+T` keeps `[shell].directory` → `~`.

### Host security enforcement rejects untrusted paths while pinning valid directories
- **Given:** Valid local directories and untrusted metadata forms (remote authority, `127.0.0.1`, UNC `//server/share` or `\\server\share`, traversal `..`, backslash-encoded URI, Win32 device `\\?\...`, mapped drive, reparse point, or nonexistent path).
- **When:** `harbor_pty::local_directory` validates each candidate during split or in-group new-tab resolution.
- **Then:** Valid local directories return a `LocalDirectory` with ancestor handles pinned alive across `spawn_session`; all untrusted or missing paths return `None` without mutating process `current_dir()` and fall back cleanly to the next precedence tier.

## Decisions

- **Choice:** Strictly reserve `OSC 9;9` inside `osc9.rs` (matching `OSC 9;4`) and normalize into `WorkingDirectoryMetadata` without percent-decoding.
  - **Reason/source:** Confirmed during `grimoire-refine` / [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md); extends [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md) so malformed `9;9;...` never becomes a user notification and reuses `OSC 7`'s metadata/validation pipeline.
- **Choice:** Prioritize validated local active-pane CWD over `group.default_directory` and `[shell].directory` on both splits and same-group new tabs (`TabActionDto::New` / `NewInGroup(gid)` when active tab belongs to `gid`).
  - **Reason/source:** Confirmed by the user during `grimoire-refine` / [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md); amends [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0122](../adr/0122-home-directory-launch-fallback-and-tilde-expansion.md), and [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md).
- **Choice:** Keep empty/non-active group `+` using `group.default_directory`, ungrouped `Ctrl+T` using `[shell].directory → ~`, and Named Session Profiles using [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md) / [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md) precedence (automatically gaining `OSC 9;9`), with no `harbor-ipc` protocol bump.
  - **Reason/source:** Confirmed during `grimoire-refine` / [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md); CWD tracking and spawn resolution stay server-authoritative ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
- **Provisional assumptions (low-risk, reversible):**
  - Bare `OSC 9;9` (missing second semicolon) is consume-ignored, `OSC 9;9;` (empty path) emits `WorkingDirectoryReset` (matching `OSC 7;`), and `OSC 9;9;""` (empty quoted string) is consume-ignored.
  - Max path length for `OSC 9;9` is `2048` bytes (matching `OSC 7`'s `MAX_PATH_BYTES`), checked against the unquoted path payload before normalization.
  - When a split pane has no valid CWD and belongs to a group whose `group.default_directory` is invalid/missing, it fails visibly consistent with ADR 0123's `shell_command_for_group`.

## Test Plan

- **Unit tests (`harbor-terminal` & `harbor-pty`):** `OSC 9;9` Windows unquoted/quoted paths, drive root (`C:\`, `C:/`), trailing slash, spaces/Unicode, semicolons inside paths, POSIX paths, `9;9;` reset vs bare `9;9` / `9;9;""` ignore, malformed/oversized/control-char/invalid-UTF-8/unmatched-quote/relative/drive-relative/UNC/device rejection with no `OSC 9` notification fallback, `OSC 7` coexistence, `BEL`/`ST` fragmentation, `RIS` reset, and `local_directory` validation/pinning.
- **Workspace tests (`harbor-server`):** Split-pane and in-group new-tab precedence over `[shell].directory` and `group.default_directory`, non-active/empty group `+` isolation, ungrouped `Ctrl+T` unchanged behavior, Named Session Profile `OSC 9;9` fallback, hover-merge `OSC 9;9` directory inference, untrusted/missing CWD fallback, and visible failure on broken `group.default_directory`. (Update existing tests in `crates/harbor-server/src/workspace/tests.rs` that asserted the superseded `[shell].directory > OSC 7` rule.)
- **Quality gates:**
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`

## Out of Scope

- Automatic rewriting of user PowerShell/bash profile files on disk or mandatory prompt injection / `scripts/shell/harbor-project.ps1` sourcing.
- Unsafe inheritance of remote, UNC, Win32 device, mapped-drive, traversal, or reparse-point paths.
- `harbor-ipc` protocol version bump (CWD tracking and launch resolution remain server-authoritative).
