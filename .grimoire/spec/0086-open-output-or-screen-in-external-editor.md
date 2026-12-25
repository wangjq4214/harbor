# Open Tracked OSC 133 Command Output or Current Screen in External Editor

**Spec ID:** 0086
**Status:** Draft
**Date:** 2026-12-25
**Sources:** [Issue #316](https://github.com/wangjq4214/harbor/issues/316), [Issue #271](https://github.com/wangjq4214/harbor/issues/271), User clarification conversation (2026-12-25), [ADR 0144](../adr/0144-external-editor-output-inspection-and-snapshot-policy.md), [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0138](../adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md), [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md), [ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md)

## Requirements

1. **Command surface, availability, and input gating:**
   - Register a single command `shell.open-output-in-editor` in `harbor-app`'s command registry (`palette_visible = true`, default chord `None`, bindable under `[keybindings]` per [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md) and [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md)).
   - Set availability to `AvailabilityPolicy::ActiveTerminal` so the command is usable on the primary screen, on the alternate screen, and in the floating scratchpad when focused.
   - Gate dispatch behind `Confirmation Input Gate` ([ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md)) and exact live `SessionId` validation on `harbor-server`. Stale or missing session IDs perform no extraction, file write, or process launch.

2. **Target content resolution and plain UTF-8 extraction:**
   - On the primary screen, resolve the target `OSC 133` command output using the existing precedence in [command_tracker.rs](../../crates/harbor-terminal/src/command_tracker.rs) ([ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md)):
     1. Focused prompt-navigated command (`PreviousPrompt` / `NextPrompt`).
     2. Command overlapping the user's active selection.
     3. Latest executed `OSC 133` command.
   - Fall back to the current visible viewport (`capture_visible_text` in [screen.rs](../../crates/harbor-terminal/src/screen.rs)) whenever no tracked `OSC 133` command output is available, the resolved command output is empty or evicted, or the session is on the alternate screen.
   - Export plain, reflow-normalized UTF-8 text without ANSI/VT escape sequences and without any added metadata header (consistent with `shell.copy-command-output` and `harbor ctl capture`).
   - Do not rely on non-standard shell wrappers; ordinary shells without `OSC 133` must work cleanly.
   - *(Explicit assumption)* Extraction is read-only: unlike `shell.copy-command-output`, it does not overwrite the user's active selection or alter viewport scroll offset.
   - *(Explicit assumption)* If extracted text is completely empty (e.g., an empty/unwritten viewport after fallback), emit a non-blocking `NotificationCard` notice instead of creating an empty file and launching the editor.

3. **Structured `[editor]` configuration and resolution precedence:**
   - Add an optional `[editor]` table in `harbor-config` (`config.toml`) with:
     - `program`: required non-empty string without NUL bytes when `[editor]` is present.
     - `args`: optional array of strings without NUL bytes (default empty).
     - Unknown keys rejected as configuration errors.
   - Validate `[editor]` under strict complete-candidate atomic manual and watched live reload ([ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md)); on startup, recover invalid `[editor]` tables back to defaults with a diagnostic notice.
   - Resolve the editor in strict precedence order:
     1. Configured `[editor]` table (`program` + `args`).
     2. `$VISUAL` environment variable.
     3. `$EDITOR` environment variable.
     4. Windows `notepad.exe` fallback when none of the above are configured or non-empty.
   - For `$VISUAL` and `$EDITOR`, check whether the trimmed value matches an existing executable path verbatim first; otherwise parse it into structured argv using quote-aware splitting (without invoking a shell) and reject empty values, NUL bytes, or control characters (`\r`, `\n`).

4. **Safe structured process launch:**
   - Spawn the resolved editor directly as a detached external OS process (`std::process::Command` / `CreateProcess`) using structured `program` and `args`. Never invoke `cmd /c`, `pwsh -Command`, or perform raw shell string interpolation.
   - *(Explicit assumption)* Pass the snapshot file path by replacing any literal `{path}` token occurrences inside `args`; if no `{path}` argument/token is present, append the snapshot path as the final argument.
   - *(Explicit assumption)* Reject Windows `.cmd` / `.bat` batch shims (e.g., `code.cmd`) rather than routing through `cmd.exe`, surfacing an actionable non-blocking `NotificationCard` notice pointing the user to the underlying `.exe` binary.
   - On any resolution, validation, write, or spawn failure (including missing executable or permission error), show a non-blocking `NotificationCard` ([ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md)) without crashing Harbor or stealing terminal focus on success/failure beyond the OS launching the external window.

5. **Temporary snapshot lifecycle, isolation, and privacy:**
   - *(Explicit assumption — internal bounds mirror [ADR 0138](../adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md) and `HistoryLimits::MAX_BYTES`)* Store UTF-8 `.txt` snapshot files (`harbor-out-<ts>-<rand>.txt`) inside an isolated `editor-snapshots` directory following [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md) and [ADR 0138](../adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md):
     - Installed mode: `%TEMP%\harbor\editor-snapshots`.
     - Portable mode: `<portable_dir>\tmp\editor-snapshots`.
     - Dev / named instances: isolated under `instances/<instance_key>/editor-snapshots`.
   - Protect the directory on Windows with a current-user-only DACL (rejecting insecure/reparse directories following [clipboard_image.rs](../../src/clipboard_image.rs)).
   - Enforce fixed internal limits (not exposed in `config.toml`):
     - Per-snapshot maximum size: `16 MiB` UTF-8 bytes (aligned with `HistoryLimits::MAX_BYTES`).
     - Directory quota: max `50` files and max `128 MiB` total bytes (oldest-first FIFO eviction before writing).
     - TTL cleanup: delete managed `harbor-out-*.txt` files older than `24 hours` on startup and before each write.
     - Do **not** wipe the directory on clean exit so detached external editors can continue reading recently opened snapshots.
   - Never log snapshot contents or user snapshot file paths, and exclude `editor-snapshots` from diagnostics exports.

6. **Bilingual documentation and verification gates:**
   - Update user-facing documentation in lockstep across English and Simplified Chinese ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)): `docs/app/commands.md`, `docs/app/configuration.md`, `docs/terminal/security.md`, and their `docs/zh-CN/` mirrors.
   - Satisfy Issue [#316](https://github.com/wangjq4214/harbor/issues/316) gates: `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, `python scripts/docs/check_docs.py` (or `pwsh -NoProfile -File scripts/dev/check_quick.ps1`), and interactive Windows GUI verification evidence.

## Solution

Expose `AppCommand::OpenOutputInEditor` (`shell.open-output-in-editor`) in `harbor-app` and `harbor-app-ui`'s Command Palette. When invoked and not blocked by `Confirmation Input Gate`, `harbor` sends `ClientMessage::OpenOutputInEditor { session_id }` over `harbor-ipc` (bumped from `PROTOCOL_VERSION = 22` to `23`). `harbor-server` validates the live `SessionId`, extracts the target text read-only via `harbor-terminal` (OSC 133 resolution with visible-viewport fallback), and replies with `HostEffectDto::OpenInExternalEditor { text }` (or a non-blocking notice if empty).

In parallel, `harbor-config` parses and validates `[editor]` (`EditorSettings { program, args }`) and `harbor-server` broadcasts it inside `ConfigUpdateDto` during snapshot sync and atomic hot reload. On receiving `HostEffectDto::OpenInExternalEditor { text }`, the `harbor` client resolves the editor (`[editor]` → `$VISUAL` → `$EDITOR` → `notepad.exe`), writes the UTF-8 snapshot via an isolated current-user-DACL `editor-snapshots` store (mirroring [clipboard_image.rs](../../src/clipboard_image.rs)), and spawns the external process directly with structured argv. Errors at any stage report through `NotificationCard`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Command registry & palette | `harbor-app` / `harbor-app-ui` → `harbor` client | `shell.open-output-in-editor` invocation (Command Palette or `[keybindings]`) when active terminal exists and confirmation gate is closed | Dispatches `OpenOutputInEditor` intent targeting active/focused pane or scratchpad session |
| Config & live reload | `harbor-config` → `harbor-server` → `harbor` client (`ConfigUpdateDto`, IPC v23) | Valid `[editor]` table (`program`, optional `args`, no unknown keys/NUL); atomic reload rules | Latest accepted `Option<EditorSettings>` cached on client for launches without restart |
| Authoritative extraction | `harbor` client → `harbor-server` → `harbor-terminal` (`ClientMessage::OpenOutputInEditor`, IPC v23) | Exact live `SessionId` | Read-only plain UTF-8 text (`HostEffectDto::OpenInExternalEditor { text }`) from OSC 133 output or visible viewport fallback, or nothing for stale session |
| Snapshot store & launcher | `harbor` client → OS filesystem & `CreateProcess` | Extracted UTF-8 text + resolved `Option<EditorSettings>` + `$VISUAL`/`$EDITOR` env | Bounded DACL-protected `.txt` snapshot and detached direct process spawn, or content-free `NotificationCard` error |

## End-to-End Tests

### Tracked OSC 133 command output opens in configured `[editor]`
- **Given:** A primary-screen shell emitting `OSC 133` `A`/`B`/`C`/`D` markers for multiple commands, and `[editor]` configured to a test `.exe` recording its received argv and file contents.
- **When:** The user invokes `shell.open-output-in-editor` (a) with no prompt navigation or selection, (b) after navigating to an earlier command via `PreviousPrompt`, and (c) with a user selection overlapping a specific command.
- **Then:** Case (a) writes and opens the latest command's plain reflow-normalized output, case (b) opens the navigated command's output, and case (c) opens the selection-targeted command's output—all without altering viewport scroll offset or overwriting active selection.

### Non-OSC-133 shell and alternate screen fall back to visible viewport
- **Given:** (a) An ordinary shell session with no `OSC 133` markers containing visible output, or (b) a session currently on the alternate screen (e.g., `less` or a TUI).
- **When:** The user invokes `shell.open-output-in-editor`.
- **Then:** Harbor writes the current visible viewport's plain UTF-8 text (no ANSI escapes, no header) and launches the resolved external editor with no error notice.

### Editor resolution precedence and atomic `[editor]` hot reload
- **Given:** Varying combinations of `[editor]`, `$VISUAL`, and `$EDITOR` environment variables.
- **When:** `shell.open-output-in-editor` runs with: (1) all three set, (2) only `$VISUAL` and `$EDITOR` set, (3) only `$EDITOR` set, (4) none set; and separately when `config.toml` is hot-reloaded first with a valid `[editor]` update and then with an invalid `[editor]` table (e.g., unknown key or empty `program`).
- **Then:** Precedence selects `[editor]` > `$VISUAL` > `$EDITOR` > `notepad.exe`; the valid hot reload updates subsequent launches without restart, and the invalid reload is rejected atomically while preserving the previous `[editor]` setting.

### Structured argument safety and shim/failure reporting
- **Given:** A `$EDITOR` or `[editor]` path containing spaces or shell metacharacters (e.g., `&`, `|`, `;`, `%TEMP%`, `$(echo hi)`), a missing executable path, or a `.cmd` / `.bat` shim path (e.g., `code.cmd`).
- **When:** The user invokes `shell.open-output-in-editor`.
- **Then:** Metacharacters are passed verbatim as structured argv without shell execution; missing binaries and rejected `.cmd`/`.bat` shims produce a non-blocking `NotificationCard` error notice without crashing Harbor or spawning a shell interpreter.

### Confirmation Input Gate and stale `SessionId` suppression
- **Given:** Either an active `In-Window Confirmation Overlay` (`Confirmation Input Gate`) or a stale `SessionId` sent over IPC after a session closes.
- **When:** `shell.open-output-in-editor` is triggered or `ClientMessage::OpenOutputInEditor` arrives for the stale session.
- **Then:** No snapshot file is written and no external editor process is spawned.

### Bounded isolated snapshot store and privacy
- **Given:** Installed, Portable, and named-instance configurations, plus pre-existing expired (`> 24h`) and over-quota (`> 50` files or `> 128 MiB`) snapshot files.
- **When:** Harbor starts up and handles `HostEffectDto::OpenInExternalEditor { text }`.
- **Then:** Snapshots are written to the mode/instance-isolated `editor-snapshots` directory with a current-user-only Windows DACL, expired files are removed, oldest files are evicted FIFO to satisfy quotas, files remain present across clean exit, and neither snapshot text nor snapshot paths appear in logs or diagnostics bundles.

## Decisions

- **Choice:** Single smart command (`shell.open-output-in-editor`) prioritizing resolved `OSC 133` command output with automatic visible-viewport fallback.
  - **Reason/source:** Confirmed by user (2026-12-25); [ADR 0144](../adr/0144-external-editor-output-inspection-and-snapshot-policy.md), [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md).
- **Choice:** Editor resolution order `[editor]` (`program` + optional `args`, atomically reloaded) → `$VISUAL` → `$EDITOR` (structured argv without shell interpolation) → Windows `notepad.exe`.
  - **Reason/source:** Confirmed by user (2026-12-25); [ADR 0144](../adr/0144-external-editor-output-inspection-and-snapshot-policy.md), [ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md).
- **Choice:** Plain reflow-normalized UTF-8 text (no ANSI sequences, no metadata header) and unbound default keybinding (`None`, palette-visible and `[keybindings]`-configurable).
  - **Reason/source:** Confirmed by user (2026-12-25); [ADR 0144](../adr/0144-external-editor-output-inspection-and-snapshot-policy.md), [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md).
- **Choice:** *(explicit assumption)* Read-only extraction that preserves existing user selection and viewport scroll offset.
  - **Reason/source:** Low-risk default differentiating inspection in an external editor from `shell.copy-command-output` (which selects what it copies).
- **Choice:** *(explicit assumption)* Support literal `{path}` substitution inside `[editor].args`, otherwise append the snapshot path as the final argument.
  - **Reason/source:** Low-risk structured-argument convention enabling flags like `--goto` / `-n` without shell interpolation.
- **Choice:** *(explicit assumption)* Reject `.cmd`/`.bat` batch shims with an actionable `NotificationCard` notice directing users to the underlying `.exe` binary.
  - **Reason/source:** Avoids invoking `cmd.exe` for shim execution while keeping the launcher strictly free of shell interpolation.
- **Choice:** *(explicit assumption)* Emit a non-blocking `NotificationCard` instead of opening an empty file when extracted text is completely empty after fallback.
  - **Reason/source:** Low-risk UX default avoiding surprising blank editor windows.
- **Choice:** *(explicit assumption)* Use fixed internal `editor-snapshots` bounds (`16 MiB` per file matching `HistoryLimits::MAX_BYTES`, `50` files / `128 MiB` FIFO quota, `24h` TTL, no clean-exit wipe) mirroring [ADR 0138](../adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md).
  - **Reason/source:** Reuses proven isolation, DACL, and retention design from [clipboard_image.rs](../../src/clipboard_image.rs) without widening `config.toml`.

## Test Plan

- **Unit & integration tests:**
  - `harbor-config`: valid `[editor]` parsing, optional `args`, rejection of unknown keys/empty `program`/NUL bytes, startup fallback vs. strict atomic live reload.
  - `harbor-terminal`: read-only `OSC 133` output resolution (latest, navigated, selection-overlapping) with fallback to `capture_visible_text` on missing/empty/evicted output and alternate screen, verifying selection and `view_offset` remain unchanged.
  - `harbor-ipc`: `PROTOCOL_VERSION == 23` checks and codec round-trip tests for `ClientMessage::OpenOutputInEditor`, `HostEffectDto::OpenInExternalEditor`, and `ConfigUpdateDto.editor`.
  - `harbor-server`: live vs. stale `SessionId` gating, `ConfigUpdateDto` propagation on reload, and scratchpad session support.
  - `harbor-app` / `harbor-app-ui`: command registry presence, `palette_visible = true`, default chord `None`, `ActiveTerminal` availability, and `[keybindings]` override support.
  - `src/`: `$VISUAL`/`$EDITOR` quote-aware argv parser (exact path with spaces, quoted args, metacharacters, control-char rejection), `{path}` placeholder vs. trailing path, `.cmd`/`.bat` rejection, `editor-snapshots` isolation/DACL/FIFO eviction/TTL cleanup/size cap, and `NotificationCard` error reporting without logging text/paths.
- **Quality gates:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (includes `scripts/docs/check_docs.py` bilingual check)
- **Interactive Windows GUI verification:**
  - Primary `pwsh` with `OSC 133` opening latest and navigated command output in a real external editor (e.g., `Code.exe` / Notepad++).
  - Ordinary `cmd` without `OSC 133` and alternate-screen TUI falling back cleanly to current visible screen.
  - Default `notepad.exe` fallback when `[editor]`, `$VISUAL`, and `$EDITOR` are unset.
  - Non-blocking `NotificationCard` shown for missing binary or `code.cmd` shim.

## Out of Scope

- Non-standard shell wrappers that break ordinary shells without `OSC 133`.
- Raw shell string interpolation (`cmd /c`, `pwsh -Command`) for editor launch.
- Launching TUI editors (`nvim`, `vim`, etc.) inside a new Harbor tab/pane.
- Exporting ANSI/VT escape sequences or prepending metadata headers.
- Automatic remote upload or remote-host editing for SSH panes.
- Exposing snapshot directory, quota, or TTL settings in `config.toml`.
- Sibling Issue [#271](https://github.com/wangjq4214/harbor/issues/271) items: [#313](https://github.com/wangjq4214/harbor/issues/313) (scrollbar marks), [#314](https://github.com/wangjq4214/harbor/issues/314) (sticky prompt header), and [#315](https://github.com/wangjq4214/harbor/issues/315) (command execution duration).

## Future Evolution

- Opening TUI editors (`nvim`, `vim`) inside an embedded Harbor tab/pane if users request in-app editing workflows.
- Adding a separate "open full scrollback" command if visible-viewport fallback proves too narrow for non-`OSC 133` sessions.
- Safe Windows launcher resolution for common batch shims (e.g., resolving `code.cmd` → `Code.exe` without invoking `cmd.exe`) if configuring `code` directly becomes a frequent friction point.
