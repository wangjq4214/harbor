# External Editor Output Inspection and Snapshot Policy

**Status:** Active
**Date:** 2026-12-25
**Applies to:** `src/external_editor.rs`, `crates/harbor-config/src/lib.rs`, `crates/harbor-server/src/workspace/commands.rs`, `crates/harbor-app/src/command/registry.rs`
**Enforced by:** `src/external_editor.rs`, `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-terminal/tests/command_workflows.rs`
**Revisit when:** External editor launch resolves Windows batch shims directly or adds in-app TUI editor tab spawning.
**Extends:** [ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md), [ADR 0063](./0063-root-composable-escape-and-quiet-configuration-notices.md), [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md), [ADR 0131](./0131-dev-and-named-instance-server-isolation.md), [ADR 0138](./0138-drag-drop-file-paths-and-clipboard-image-injection.md)

## Context

GitHub Issue [#316](https://github.com/wangjq4214/harbor/issues/316) (parent [#271](https://github.com/wangjq4214/harbor/issues/271)) lets users inspect long tracked `OSC 133` command output—or the current terminal screen when no tracked command output is available—in their preferred external editor.

Existing repository boundaries constrain the design:

1. **OSC 133 tracking and plain-text extraction:** `harbor-terminal` already tracks bounded primary-buffer `OSC 133` command anchors ([ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md)) and provides plain reflow-normalized text extraction (`select_and_extract_command_output` / `capture_visible_text`) without relying on custom shell wrappers.
2. **Client-server ownership:** `harbor-server` owns authoritative terminal state and configuration reloading, while `harbor` owns the active desktop session, host effects (`HostEffectDto`), and non-blocking `NotificationCard` notices ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0063](./0063-root-composable-escape-and-quiet-configuration-notices.md)). `harbor-ipc` is currently at `PROTOCOL_VERSION = 22`.
3. **Launch safety and temporary-file isolation:** Launching external editors through raw shell command interpolation risks argument injection and unintended command execution when paths or environment variables contain metacharacters. Temporary files holding terminal output carry the same privacy, multi-instance isolation ([ADR 0131](./0131-dev-and-named-instance-server-isolation.md)), and bounded-retention requirements established for clipboard screenshots in [ADR 0138](./0138-drag-drop-file-paths-and-clipboard-image-injection.md).

## Decision

1. **Single smart command (`shell.open-output-in-editor`):**
   - Register one palette-visible, unbound-by-default `AppCommand` (`shell.open-output-in-editor`, user-bindable via `[keybindings]`, [ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md)).
   - On the primary screen, resolve the target `OSC 133` command using the existing precedence (focused navigated prompt → overlapping user selection → latest executed command, [ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md)).
   - When no tracked `OSC 133` command output is available, the output is empty/evicted, or the session is on the alternate screen, fall back to the current visible viewport (`capture_visible_text`).
   - Export plain reflow-normalized UTF-8 text without ANSI escape sequences or added metadata headers. Require zero non-standard shell wrappers so ordinary shells without `OSC 133` continue working cleanly.

2. **Structured `[editor]` configuration and safe direct external launch:**
   - Add an optional `[editor]` TOML table accepting structured `program` and optional `args` (unknown keys and NUL bytes rejected), validated under atomic manual/watched reload ([ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md)).
   - Resolve the external editor in order: `[editor]` → `$VISUAL` → `$EDITOR` (parsed into structured argv without invoking a shell) → Windows `notepad.exe` fallback when none are configured.
   - Spawn the editor directly as a detached external OS process using structured arguments rather than raw shell string interpolation (`cmd /c`, `pwsh -Command`).

3. **Server-extract / client-launch boundary (`harbor-ipc` v23):**
   - `harbor-server` performs authoritative text extraction gated by exact `SessionId` and `Confirmation Input Gate` ([ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md)), and sends the extracted text to `harbor` via `HostEffectDto`.
   - `harbor` receives resolved `[editor]` settings in `ConfigUpdateDto`, writes the snapshot file, spawns the external editor in the active user desktop session, and surfaces launch/resolution failures via non-blocking `NotificationCard` notices ([ADR 0063](./0063-root-composable-escape-and-quiet-configuration-notices.md)).

4. **Isolated, bounded, current-user-DACL `.txt` snapshot storage:**
   - Store UTF-8 `.txt` snapshots in an isolated `editor-snapshots` directory following [ADR 0131](./0131-dev-and-named-instance-server-isolation.md) and [ADR 0138](./0138-drag-drop-file-paths-and-clipboard-image-injection.md) (Installed, Portable, and dev/named-instance paths) protected by a current-user-only Windows DACL.
   - Enforce bounded retention (per-snapshot ceiling, oldest-first FIFO file/size eviction, and TTL cleanup on startup and write) while retaining snapshots across clean exit so detached external editors can continue reading them.
   - Never write snapshot contents or user snapshot paths into diagnostic bundles or logs.

## Alternatives Rejected

- **Separate commands for `OSC 133` command output vs. current screen:** Rejected to keep the command surface lean and match Issue [#316](https://github.com/wangjq4214/harbor/issues/316) with one predictable smart fallback command.
- **Failing without fallback when `[editor]`, `$VISUAL`, and `$EDITOR` are unset:** Rejected in favor of Windows `notepad.exe` so the command works out of the box on clean Windows installations.
- **Raw shell string interpolation (`cmd /c` / `pwsh -Command`):** Rejected due to command-injection risk and fragile quoting on spaces and shell metacharacters.
- **Launching TUI editors inside a new Harbor tab/pane in v1:** Rejected to keep v1 focused on direct detached external editor inspection without mixing terminal-session spawning semantics into this command.

## Consequences

- Users can inspect long `OSC 133` command outputs or the current visible screen in their configured external editor (or `notepad.exe` by default) from the Command Palette or a custom keybinding, including on shells without `OSC 133`.
- `harbor-ipc` `PROTOCOL_VERSION` bumps from `22` to `23` to carry the extraction request, extracted text effect, and hot-reloaded `[editor]` configuration, requiring matching `harbor` and `harbor-server` builds.
- Temporary snapshot files remain accessible to detached GUI editors after Harbor closes, while staying bounded, isolated per user/instance, and excluded from diagnostics.
- Opening TUI editors (e.g., `nvim`, `vim`) inside an embedded Harbor tab/pane is deferred outside v1.
