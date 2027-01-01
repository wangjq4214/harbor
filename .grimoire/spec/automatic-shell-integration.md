# Automatic Shell Integration Injection

**Updated:** 2027-01-01
**Sources:** [Issue #352](https://github.com/wangjq4214/harbor/issues/352) (Roadmap #275 Phase 3 / M7; Related: #291, #302, #271), User clarification conversation (2027-01-01, A1–A3), [lib.rs](../../crates/harbor-config/src/lib.rs), [shell.rs](../../crates/harbor-config/src/parse/shell.rs), [profiles.rs](../../crates/harbor-config/src/profiles.rs), [shells.rs](../../crates/harbor-config/src/shells.rs), [spawn.rs](../../crates/harbor-pty/src/windows/spawn.rs), [launch.rs](../../crates/harbor-server/src/workspace/launch.rs), [shell_inherit.rs](../../crates/harbor-server/src/workspace/shell_inherit.rs), [osc9.rs](../../crates/harbor-terminal/src/parser/osc9.rs), [osc133.rs](../../crates/harbor-terminal/src/parser/osc133.rs), [shell_integration.rs](../../crates/harbor-terminal/src/screen/shell_integration.rs)
**ADRs:** [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md), [ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md), [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0110](../adr/0110-last-recognized-agent-launch-with-original-arguments.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md), [ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md), [ADR 0134](../adr/0134-reusable-shell-definitions-and-launch-overrides.md), [ADR 0136](../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md)

## Requirements

1. **Configuration & live reload (`harbor-config`):**
   - Add `[shell].integration` as a boolean defaulting to `true` (opt-out via `integration = false`).
   - Add optional `[profiles.<id>].integration` as a boolean override. *(Explicit assumption)* When omitted on a profile, it inherits `[shell].integration`: setting `[shell].integration = false` disables injection for profiles that do not explicitly set `integration = true`, while `[profiles.<id>].integration = false` opts a single profile out.
   - Keep `[shells.<id>]` unchanged (`program`, `args`, and `environment` only, per [ADR 0134](../adr/0134-reusable-shell-definitions-and-launch-overrides.md)).
   - Validate atomically on live reload ([ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md)): non-boolean values reject live reload atomically and fall back to default on startup with a diagnostic; accepted changes apply strictly to future spawned sessions without disturbing running shells.
   - Never modify any user profile files on disk (`$PROFILE`, `.bashrc`, `.zshrc`, `config.fish`, Windows registry `AutoRun`, etc.).

2. **Built-in script materialization, provenance cleanliness, and safe-skip rules (`harbor-server` / `harbor-pty`):**
   - *(Explicit assumption)* Embed integration scripts in `harbor-server` (e.g., via `include_str!`) and materialize them idempotently and atomically into a Harbor-owned, current-user-DACL, portable/instance-isolated runtime directory (e.g., `shell-integration/` under the instance or portable state directory per [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md) and [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md)).
   - Keep `LaunchProvenance` (`program`, `args`, `initial_directory`) free of internal injection bootstrap arguments so Quick Save and split-pane provenance remain accurate ([ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0110](../adr/0110-last-recognized-agent-launch-with-original-arguments.md), [ADR 0136](../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md)).
   - *(Explicit assumption)* Automatically skip injection when launch arguments indicate a non-interactive or custom-entry invocation:
     - `pwsh.exe` / `powershell.exe`: `-Command` / `-c`, `-File` / `-f`, `-EncodedCommand` / `-e`, `-NonInteractive`, `-NoProfile`, `-NoExit`.
     - `cmd.exe`: `/C`, `/K` with a command, or a pre-customized `PROMPT`.
     - `wsl.exe`: `-e` / `--exec` / `--` launching a non-shell command.
     - Git Bash (`bash.exe`): `-c`, `--norc`, `--noprofile`, `--rcfile`.
   - Skip injection for Project Recipe one-shot launches and `OSC 7577` resumed sessions; clean split panes created from those sessions still receive integration per [ADR 0136](../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md).
   - Enforce idempotency (e.g., `HARBOR_SHELL_INTEGRATION` guard) so nested shells or repeated sourcing do not double-wrap prompts or emit duplicate `OSC 133` markers.

3. **PowerShell (`pwsh.exe` and `powershell.exe`):**
   - Emit `OSC 9;9` for `FileSystem` provider locations (skipping non-`FileSystem` providers such as `HKLM:` or `Cert:`) and `OSC 133` (`A` / `B` / `C` / `D;<exit_code>`) without clobbering `$?` or `$LASTEXITCODE`.
   - Preserve normal user `$PROFILE` loading without editing `$PROFILE` on disk, wrapping whichever `prompt` function is active after profile load.
   - Remain compatible with Starship (`Invoke-Starship-PreCommand` / Starship `prompt`), Oh My Posh, and custom user `prompt` functions across both PowerShell 7+ (`pwsh.exe`) and Windows PowerShell 5.1 (`powershell.exe`), with or without `PSReadLine`.

4. **Command Prompt (`cmd.exe`):**
   - Inject `OSC 9;9` (`$E]9;9;$P$E\`) into `PROMPT` while preserving the default `$P$G` prompt display, only when `PROMPT` is not already customized in the inherited environment or configured `[shell]` / `[profiles.<id>]` `environment`.
   - Do not inject `OSC 133` for `cmd.exe`.

5. **WSL (`bash`, `zsh`, `fish`):**
   - Emit `OSC 7` (`file://<host>/<url-encoded-path>`) and `OSC 133` (`A` / `B` / `C` / `D;<exit_code>`) inside interactive WSL shells.
   - Pass the materialized script directory into WSL via `WSLENV` (with `/p` path translation), appending cleanly to any existing `WSLENV` without clobbering user entries.
   - `zsh`: inject via a `ZDOTDIR` shim that restores the user's original `ZDOTDIR` and sources standard startup files (`.zshenv`, `.zprofile`, `.zshrc`, `.zlogin`) before registering `precmd` / `preexec` hooks.
   - `fish`: inject via `XDG_DATA_DIRS` (`fish/vendor_conf.d/...`), preserving existing `XDG_DATA_DIRS` and standard `fish_prompt` / `fish_preexec` / `fish_postexec` events.
   - `bash`: inject via `--rcfile` (when no conflicting `--rcfile`, `--norc`, or `-c` is present), sourcing standard user startup files and chaining any existing `PROMPT_COMMAND` (string or array) and `DEBUG` trap safely without clobbering Starship, Oh My Posh, or user hooks.

6. **Git Bash (`bash.exe` on Windows / MSYS2):**
   - Emit `OSC 7` (or `OSC 9;9`) compatible with Harbor's existing MSYS drive-path handling (`translate_msys_drive_path` in [shell_inherit.rs](../../crates/harbor-server/src/workspace/shell_inherit.rs)) and `OSC 133` (`A` / `B` / `C` / `D;<exit_code>`).
   - Reuse the bash integration via `--rcfile`, preserving standard Git Bash startup files, existing `PROMPT_COMMAND`, and `DEBUG` traps, and skipping when `-c`, `--norc`, `--noprofile`, or `--rcfile` is explicitly passed.

7. **Bilingual documentation and verification gates:**
   - Update [docs/app/configuration.md](../../docs/app/configuration.md) + [docs/zh-CN/app/configuration.md](../../docs/zh-CN/app/configuration.md), [docs/app/getting-started.md](../../docs/app/getting-started.md) + [docs/zh-CN/app/getting-started.md](../../docs/zh-CN/app/getting-started.md), and [docs/terminal/vt.md](../../docs/terminal/vt.md) + [docs/zh-CN/terminal/vt.md](../../docs/zh-CN/terminal/vt.md) in lockstep ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)).
   - Satisfy verification gates: `pwsh -NoProfile -File scripts/dev/check_quick.ps1`, `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, and `./scripts/dev/test_pty.ps1`.

## Solution

Embed lightweight, idempotent shell integration scripts in `harbor-server`, materialize them into an isolated Harbor-owned runtime directory, and inject them strictly at interactive process-launch time without touching user profiles or polluting `LaunchProvenance`. All emitted sequences flow directly into Harbor's existing `OSC 9;9`, `OSC 7`, and `OSC 133` parser and workflow pipeline ([osc9.rs](../../crates/harbor-terminal/src/parser/osc9.rs), [osc133.rs](../../crates/harbor-terminal/src/parser/osc133.rs), [shell_integration.rs](../../crates/harbor-terminal/src/screen/shell_integration.rs)). `harbor-ipc` bumps `PROTOCOL_VERSION` from `32` to `33` to serialize `ShellSettings.integration` and `SessionProfile.integration`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Config parsing & inheritance | `harbor-config` → `harbor-server` | `[shell].integration` (`bool`, default `true`) and optional `[profiles.<id>].integration` (`Option<bool>`); atomic validation on reload | Effective per-launch boolean (`profile.integration.unwrap_or(shell.integration)`) applied strictly to future spawns; `[shells.<id>]` unchanged |
| Built-in script materializer | `harbor-server` → isolated runtime directory | Embedded scripts (`pwsh`, `bash`, `zsh`, `fish`) and portable/instance state dir | Idempotently and atomically written scripts under a current-user-DACL, portable/instance-isolated `shell-integration/` directory; zero user profile mutations |
| Launch-time shell detection & injection | `harbor-server::workspace::launch` → `harbor-pty::windows::spawn` | Effective integration flag, resolved program/args/env, safe-skip rules, Project Recipe / `OSC 7577` flags | Augmented child bootstrap args/env (`WSLENV`, `ZDOTDIR`, `XDG_DATA_DIRS`, `--rcfile`, `PROMPT`, PowerShell startup wrapper) while keeping `LaunchProvenance` free of internal injection arguments |
| Emitted VT sequences → terminal core | Child shell stdout → `harbor-terminal` parser & `Screen` | Standard `OSC 9;9`, `OSC 7`, and `OSC 133` (`A`/`B`/`C`/`D`) sequences | Existing CWD inheritance (`workspace.restore_session`, splits, new tabs), command anchors, sticky prompt header, scrollbar marks, and execution duration workflows |

## End-to-End Tests

### Default PowerShell (`pwsh.exe` and `powershell.exe`) integration
- **Given:** Stock `pwsh.exe` or `powershell.exe` with no Harbor hooks in `$PROFILE`, and default config (`[shell].integration` unset).
- **When:** A new tab spawns, runs `Set-Location` (plus a non-`FileSystem` location such as `HKLM:\`), and executes succeeding and failing commands.
- **Then:** Harbor receives `OSC 9;9` for `FileSystem` paths only (updating split/new-tab CWD and `workspace-state.json` when `restore_session = true`), receives `OSC 133` `A`/`B`/`C`/`D;<exit_code>`, preserves `$?` and `$LASTEXITCODE`, and leaves `$PROFILE` on disk untouched.

### PowerShell prompt-framework compatibility
- **Given:** A PowerShell profile loading Starship (`Invoke-Starship-PreCommand`), Oh My Posh, or a custom `prompt` function, with or without `PSReadLine`.
- **When:** Harbor launches an interactive shell with default integration enabled.
- **Then:** The user's custom prompt renders normally alongside working `OSC 9;9` and `OSC 133` emission without double-wrapping or errors.

### Command Prompt (`cmd.exe`) `OSC 9;9` injection and custom `PROMPT` preservation
- **Given:** (a) `cmd.exe` with default/unset `PROMPT`, and (b) `cmd.exe` with a custom `PROMPT` in the inherited environment or `[shell].environment`.
- **When:** Each session starts and changes directories with `cd`.
- **Then:** (a) displays the normal `$P$G` prompt while emitting `OSC 9;9` and emits no `OSC 133`; (b) preserves the custom `PROMPT` unchanged without overwriting it.

### WSL (`bash` / `zsh` / `fish`) and Git Bash injection
- **Given:** Interactive WSL `bash`, `zsh`, or `fish` sessions (with and without existing `WSLENV`, `ZDOTDIR`, `XDG_DATA_DIRS`, `PROMPT_COMMAND`, or `DEBUG` trap), and a Windows Git Bash (`bash.exe`) session.
- **When:** Each shell starts, loads standard user startup files, changes directories, and executes commands.
- **Then:** Existing user environment variables and hooks are preserved without clobbering, `OSC 7` (with MSYS drive-path compatibility on Git Bash) and `OSC 133` markers arrive in Harbor, and WSL `--cd` / Git Bash CWD inheritance works across splits and new tabs.

### Global opt-out, per-profile override, and live reload
- **Given:** `[shell].integration = false` with profile `A` omitting `integration` and profile `B` setting `integration = true`, plus an already running tab.
- **When:** Config is live-reloaded, new sessions launch for `[shell]`, profile `A`, and profile `B`, and an invalid non-boolean `integration = "yes"` reload is attempted.
- **Then:** The already running tab is unaffected; new `[shell]` and profile `A` sessions skip injection while profile `B` receives it; the invalid reload is rejected atomically without changing accepted settings.

### Safe-skip rules, nested idempotency, and clean `LaunchProvenance`
- **Given:** Launches passing non-interactive/custom flags (`pwsh -Command`, `pwsh -NoProfile`, `cmd /C`, `wsl -e htop`, `bash -c`, `bash --rcfile ...`), Project Recipe one-shot launches, `OSC 7577` resumed sessions, or a nested interactive shell launched inside an already integrated pane.
- **When:** Each session spawns and `LaunchProvenance` is inspected (or a clean split pane is opened from a Project Recipe / resumed pane).
- **Then:** Skipped launches receive no bootstrap injection; nested shells do not emit duplicate `OSC 133` markers; `LaunchProvenance` excludes internal bootstrap args; clean split panes from Project Recipe or resumed sessions receive normal integration.

## Decisions

- **Choice:** Cover all four shell families in this release: `pwsh.exe` / `powershell.exe`, `cmd.exe`, WSL (`bash` / `zsh` / `fish`), and Git Bash (`bash.exe`).
  - **Reason/source:** Confirmed by user (2027-01-01, A1); extends [Issue #352](https://github.com/wangjq4214/harbor/issues/352) to match existing MSYS drive-path handling in [shell_inherit.rs](../../crates/harbor-server/src/workspace/shell_inherit.rs).
- **Choice:** Configure via `[shell].integration` (default `true`) with optional `[profiles.<id>].integration` override; leave `[shells.<id>]` unchanged.
  - **Reason/source:** Confirmed by user (2027-01-01, A2); aligns with [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md) and [ADR 0134](../adr/0134-reusable-shell-definitions-and-launch-overrides.md).
- **Choice:** Capture requirements in this single living spec (`.grimoire/spec/automatic-shell-integration.md`) without splitting into tickets or recording pre-code ADRs.
  - **Reason/source:** Confirmed by user (2027-01-01, A3).
- **Choice:** *(Explicit assumption)* When `[profiles.<id>].integration` is omitted, it inherits `[shell].integration` so a global opt-out disables injection unless a profile explicitly sets `integration = true`.
  - **Reason/source:** Provides predictable global opt-out semantics while allowing explicit per-profile opt-in or opt-out.
- **Choice:** *(Explicit assumption)* Embed integration scripts in `harbor-server` and materialize them idempotently and atomically into a current-user-DACL, portable/instance-isolated `shell-integration/` runtime directory.
  - **Reason/source:** Avoids modifying user profiles on disk and honors [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md) and [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md).
- **Choice:** *(Explicit assumption)* Apply explicit safe-skip argument checks for non-interactive/custom-entry launches across all four shell families, plus Project Recipe one-shot launches and `OSC 7577` resumed sessions, and guard against nested double-injection via an environment marker (e.g., `HARBOR_SHELL_INTEGRATION`).
  - **Reason/source:** Prevents breaking scripted invocations, custom user startup flags, or resumed agent argument boundaries ([ADR 0133](../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md), [ADR 0136](../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md)).
- **Choice:** Keep `LaunchProvenance` free of internal bootstrap injection arguments and bump `harbor-ipc` `PROTOCOL_VERSION` from `32` to `33` for `ShellSettings.integration` and `SessionProfile.integration`.
  - **Reason/source:** Protects Quick Save and split-pane provenance accuracy ([ADR 0110](../adr/0110-last-recognized-agent-launch-with-original-arguments.md), [ADR 0136](../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md)) and preserves wire compatibility for serialized `Settings`/`SessionProfile` payloads ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).

## Test Plan

- **Unit & integration tests:**
  - `harbor-config`: default `[shell].integration = true`, explicit `false`, `[profiles.<id>].integration` inheritance and override (`true` / `false` / omitted), rejection of `[shells.<id>].integration`, startup fallback + diagnostic and atomic live-reload rejection for non-boolean values.
  - `harbor-server` / `harbor-pty`: script materializer idempotency/isolation/DACL checks, shell detection and safe-skip argument matrices (`pwsh`, `powershell.exe`, `cmd.exe`, `wsl.exe`, Git Bash `bash.exe`), Project Recipe and `OSC 7577` resume skipping, `WSLENV` / `ZDOTDIR` / `XDG_DATA_DIRS` / `PROMPT` merging without clobbering existing entries, and `LaunchProvenance` cleanliness.
- **PTY / real-shell tests:**
  - `./scripts/dev/test_pty.ps1` plus real ConPTY verification of `pwsh.exe` (and `powershell.exe` when available), `cmd.exe`, and Git Bash / WSL where installed: verify emitted `OSC 9;9` / `OSC 7` / `OSC 133` sequences, `$?` / `$LASTEXITCODE` preservation, non-`FileSystem` PowerShell provider skipping, custom `PROMPT` preservation, and Starship / custom `prompt` compatibility.
  - Verify `workspace-state.json` CWD persistence when `[workspace].restore_session = true` alongside automatic shell integration.
- **Quality gates:**
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`

## Out of Scope

- Modifying user profile files on disk (`$PROFILE`, `.bashrc`, `.zshrc`, `config.fish`, registry `AutoRun`, etc.).
- `OSC 133` injection for `cmd.exe`.
- Automatic shell integration injection for remote SSH sessions.
- Automatic injection of `harbor-project.ps1` / `harbor-project.bash` agent-recognition hooks.
- Adding an `integration` key to `[shells.<id>]`.

## Future Evolution

- Optional per-shell-family toggles (e.g., disabling only `cmd` or `wsl`) if users need finer control than `[shell].integration` and `[profiles.<id>].integration`.
- Optional integration with `harbor-project.ps1` / `harbor-project.bash` agent recognition once standalone opt-in boundaries are revisited.
- Support for additional shells (e.g., `nushell`, `elvish`) if requested.
