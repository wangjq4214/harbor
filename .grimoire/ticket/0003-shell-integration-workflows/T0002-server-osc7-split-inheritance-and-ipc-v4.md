# Server OSC 7 Split Inheritance and IPC v4 Synchronization

**Ticket ID:** T0002
**Source:** [Spec 0059](../../spec/0059-shell-integration-workflows.md), GitHub Issue #160, [ADR 0119](../../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0106](../../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md)
**Status:** Done

## Goal

Wire strict host-owned OSC 7 local working-directory inheritance exclusively into `harbor-server`'s default-shell `SplitPane` flow (keeping `NewTab` on the default directory and named profiles on ADR 0106), and upgrade `harbor-ipc` to `PROTOCOL_VERSION` 4 to synchronize prompt navigation, single-command output highlight/copy, and latest command exit status between `harbor-server` and `harbor`.

## Affected Surfaces

- `src/profile_launch.rs` and/or shared host local-directory validation helper consumed by `crates/harbor-server`
- `crates/harbor-server/src/workspace.rs`, `crates/harbor-server/src/runtime.rs`
- `crates/harbor-ipc/src/lib.rs`, `protocol.rs`, `codec.rs`, and IPC tests

## Approach

- Share or reuse `native_local_path` + `inspect_local_directory` untrusted-URI validation in `harbor-server` so `PaneActionDto::SplitHorizontal` / `SplitVertical` checks source session OSC 7 `WorkingDirectoryMetadata` with precedence: explicit `[shell].directory` → validated local OSC 7 directory → default process directory fallback.
- Explicitly ensure `TabActionDto::New` (`NewTab` / `Ctrl+T`) does **not** inherit OSC 7 and keeps `[shell].directory` / default startup directory; ensure named profile launches continue using ADR 0106 precedence.
- Ensure malformed, remote-host, UNC/device, traversal (`.`/`..`), control-character, or non-existent OSC 7 URIs never trigger command execution or arbitrary file access and fall back cleanly without failing the split.
- Bump `harbor_ipc::PROTOCOL_VERSION` from `3` to `4` and extend `ClientMessage` / `ServerMessage` / `SessionMetadata` (or `TabSnapshot` DTO) to support:
  - Prompt navigation requests (`PreviousPrompt` / `NextPrompt` scoped to live `SessionIdDto`).
  - Command-output select & copy requests (`CopyCommandOutput` scoped to live `SessionIdDto`), updating viewport selection and returning copied text via host clipboard effect (with stale-session rejection).
  - Latest `CommandStatusDto` (`None` / `Running` / `Finished(Option<i32>)`) broadcast on change and preserved across client detach/reattach.

## Dependencies and Coordination

- **Blocked by:** `T0001`.
- **Blocks:** `T0003`, `T0004`.
- **Coordination risks:** Bumping `PROTOCOL_VERSION` from `3` to `4` requires updating IPC handshake/roundtrip tests and keeping frontend client wiring aligned in `T0003`.

## Acceptance

- [x] `SplitPane` inherits validated local OSC 7 directory when `[shell].directory` is unset, prefers `[shell].directory` when set, and falls back cleanly on missing/remote/invalid URIs.
- [x] `NewTab` (`TabActionDto::New`) does not inherit OSC 7 and retains default configured directory behavior.
- [x] Remote-host, UNC/device, backslash, control-char, traversal, and non-existent OSC 7 URIs are rejected safely before spawning without arbitrary file access or command execution.
- [x] `harbor-ipc` uses `PROTOCOL_VERSION` `4`, codec roundtrip tests pass, stale `SessionIdDto` requests are rejected, and detach/reattach restores latest `CommandStatusDto`.
- [x] Tests pass for `harbor-ipc` and `harbor-server`.

## Out of Scope

- `AppCommand`, keybindings, Command Palette UI, and exit-status badge rendering (`T0003`).
- Real Windows ConPTY manual/scripted evidence and user documentation updates (`T0004`).
