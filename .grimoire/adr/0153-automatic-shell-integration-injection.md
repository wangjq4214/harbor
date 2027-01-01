# Automatic Shell Integration Injection

**Status:** Active
**Date:** 2027-01-01
**Applies to:** `crates/harbor-config/src/lib.rs`, `crates/harbor-config/src/parse/shell.rs`, `crates/harbor-config/src/profiles.rs`, `crates/harbor-config/src/paths.rs`, `crates/harbor-ipc/src/lib.rs`, `crates/harbor-ipc/src/codec.rs`, `crates/harbor-pty/src/lib.rs`, `crates/harbor-pty/src/windows/shell_integration.rs`, `crates/harbor-pty/src/windows/spawn.rs`, `crates/harbor-server/src/shell_integration.rs`, `crates/harbor-server/src/shell_integration/scripts.rs`, `crates/harbor-server/src/workspace/launch.rs`, `crates/harbor-server/src/workspace/session.rs`
**Enforced by:** `crates/harbor-config/tests/shells.rs`, `crates/harbor-ipc/src/codec/tests.rs`, `crates/harbor-ipc/src/protocol/tests.rs`, `crates/harbor-pty/src/windows/shell_integration.rs`, `crates/harbor-server/src/shell_integration.rs`
**Revisit when:** Per-shell-family config toggles, remote SSH automatic injection, automatic `harbor-project` agent-recognition injection, or re-materialization after runtime directory deletion is required.

## Context

Harbor already parses and acts on `OSC 7`, `OSC 9;9`, and `OSC 133` ([ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md), [ADR 0128](./0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0146](./0146-osc133-scrollbar-command-marks-and-failed-navigation.md), [ADR 0147](./0147-osc133-sticky-prompt-header.md)), and `[workspace].restore_session` relies on reported local CWDs ([ADR 0132](./0132-opt-in-workspace-layout-and-session-restoration.md)). However, stock `pwsh.exe` / `powershell.exe`, `cmd.exe`, WSL shells (`bash` / `zsh` / `fish`), and Git Bash (`bash.exe`) do not emit these sequences by default, leaving shell integration features inert on fresh machines.

Alternatives considered:

- **Modifying user profile files on disk (`$PROFILE`, `.bashrc`, `.zshrc`, `config.fish`, registry `AutoRun`):** rejected to preserve Harbor's non-mutating user-environment posture.
- **Launching PowerShell with `-ExecutionPolicy Bypass -File`:** rejected because it weakens the session's execution policy; bootstrapping via `-NoExit -Command "try { Invoke-Expression ([IO.File]::ReadAllText(..., [Text.Encoding]::UTF8)) } catch {}"` works on both `pwsh.exe` and Windows PowerShell 5.1 even under `Restricted` while still loading `$PROFILE` first.
- **Injecting bootstrap arguments in `harbor-server` before platform fallback:** rejected because `program = None` can fall back across shell families (`pwsh.exe` → `powershell.exe` → `cmd.exe`) and server-side augmentation would pollute `LaunchProvenance` ([ADR 0110](./0110-last-recognized-agent-launch-with-original-arguments.md), [ADR 0136](./0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md)).
- **Omitting `integration` from the `harbor-ipc` wire codec:** rejected because `Settings` / `SessionProfile` round-tripping across client and server would silently drop the flag; `PROTOCOL_VERSION` is bumped `32 -> 33` instead.

## Decision

- **Configuration and IPC v33:**
  - Add `[shell].integration` (`bool`, default `true`) and optional `[profiles.<id>].integration` (`Option<bool>`; inherits `[shell].integration` when omitted), leaving `[shells.<id>]` unchanged ([ADR 0134](./0134-reusable-shell-definitions-and-launch-overrides.md)).
  - Validate atomically on live reload ([ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md)); accepted changes apply strictly to future spawned sessions.
  - Serialize `ShellSettings.integration` and `SessionProfile.integration` over `harbor-ipc` (`PROTOCOL_VERSION` `32 -> 33`).
- **Isolated script materialization:**
  - Embed `harbor.ps1` (using `[char]0x1b` for PS 5.1 and 7+ compatibility), `harbor.bash`, `zsh` `ZDOTDIR` shims (`.zshenv`, `.zprofile`, `.zshrc`, `.zlogin`), and `fish` `vendor_conf.d/harbor.fish` inside `harbor-server`.
  - Lazily materialize them idempotently and atomically (skipping byte-identical rewrites) into a current-user-DACL, portable/instance-isolated `shell-integration/` directory ([ADR 0057](./0057-windows-installation-and-portable-isolation.md), [ADR 0131](./0131-dev-and-named-instance-server-isolation.md)), reusing `resume_state::apply_owner_only_dacl`.
- **Launch-time augmentation and clean provenance:**
  - Pass `ShellCommand.shell_integration_dir` into `harbor-pty::windows::spawn` so `shell_integration::augment_launch` runs per candidate executable after fallback resolution while recording un-augmented `program`/`args`/`configured_environment` in `LaunchProvenance`.
  - Skip injection for non-interactive/custom flags (`-Command`/`-File`/`-NoProfile`/`-NoExit`, `/C`/`/K`, `wsl -e` non-shell commands, `bash -c`/`--norc`/`--noprofile`/`--rcfile`), Project Recipe one-shot launches, and `OSC 7577` resumed sessions ([ADR 0133](./0133-osc7577-program-resume-protocol-and-trust-policy.md)). Clean split panes from those sessions still receive integration ([ADR 0136](./0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md)).
  - Preserve existing custom `PROMPT` (enhancing only unset or exact inherited `$P$G` for `cmd.exe` `OSC 9;9` only), `WSLENV`, `ZDOTDIR`, `XDG_DATA_DIRS`, `PROMPT_COMMAND`, `DEBUG` traps, and `$?`/`$LASTEXITCODE`; guard nested shells with `HARBOR_SHELL_INTEGRATION`.

## Consequences

- Interactive `pwsh.exe`, `powershell.exe`, `cmd.exe`, WSL (`bash` / `zsh` / `fish`), and Git Bash sessions emit `OSC 9;9` / `OSC 7` / `OSC 133` out of the box without editing user profiles on disk.
- Integration tests that spoof synthetic `OSC 7` or `OSC 133` without `Set-Location` must set `[shell].integration = false` so prompt hooks do not overwrite synthetic markers.
- `ServerWorkspace` caches the materialized `shell-integration/` path for its lifetime; deleting that directory while `harbor-server` runs causes subsequent spawns to skip loading until server restart.
