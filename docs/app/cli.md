# CLI control plane (`harbor ctl`)

English | [Chinese (zh-CN)](../zh-CN/app/cli.md)

[Application guide](README.md) · [Commands and shortcuts](commands.md) · [Configuration](configuration.md) · [Troubleshooting](troubleshooting.md)

`harbor.exe ctl` exposes `harbor-server`'s regular tab groups, tabs, and panes over the existing local Windows Named Pipe (`harbor-ipc`, `ConnectMode::Control`). No remote TCP listener is opened.

## Global options and instance isolation

Global flags are accepted before or after the subcommand:

| Flag | Meaning |
| --- | --- |
| `--instance <name>` | Target a named Harbor server instance (overrides `HARBOR_INSTANCE`) |
| `--pipe <name>` | Override the Windows Named Pipe path (overrides `HARBOR_IPC_PIPE`) |
| `--json` | Emit one valid RFC 8259 JSON object to stdout on success (with `--version` or `ctl`) |
| `-V`, `--version` | Print version and embedded build metadata (`version`, `display_version`, `channel`, `build_number`, `commit` with `--json`) and exit `0` |
| `-h`, `--help` | Print usage text and exit `0` |

Endpoint resolution follows Harbor's standard precedence: `--pipe` / `HARBOR_IPC_PIPE` > `--instance` / `HARBOR_INSTANCE` > `harbor.portable` directory isolation > debug-build directory isolation > release per-user installed instance.

`harbor.exe ctl` never auto-starts `harbor-server.exe` and never displaces an already-attached GUI client. If no server is listening on the resolved pipe, the command fails fast with exit code `1`.

## Windows console behavior

Release builds of `harbor.exe` remain a single GUI-subsystem executable (`windows_subsystem = "windows"`).

- **Redirected / piped callers (scripts, editors, AI agents):** stdout, stderr, and exit codes are captured synchronously.
- **Unredirected interactive shells:** Harbor performs a best-effort `AttachConsole(ATTACH_PARENT_PROCESS)` for headless CLI modes (`ctl`, `--diagnostics`, `--quit-server`, `--version`, `--help`), but Windows GUI-subsystem launch semantics still return immediately unless stdout/stderr are redirected (for example, `harbor.exe ctl ls --json | cat` or capturing output in PowerShell).

## Target addressing and `HARBOR_PANE_ID`

Every regular workspace pane launched by `harbor-server` receives `HARBOR_PANE_ID=<pane_id>` in its child PTY environment (any stale inherited value is stripped first).

- For `split`, `send`, and `capture`, pane resolution follows: `--pane <id>` → `$HARBOR_PANE_ID` → server's currently active/focused pane.
- For `focus`, pass mutually exclusive `--pane <id>` or `--tab <id>`. If neither is supplied, `focus` falls back to `$HARBOR_PANE_ID`; otherwise it exits with code `2`.
- For `tab`, pass mutually exclusive `--tab <id>` or `--pane <id>`. If neither is supplied, `tab` falls back to `$HARBOR_PANE_ID`, then to the server's active tab.

## Subcommands

### `ls`

Lists regular tab groups, rail order, `active_tab`, tabs (including `custom_title`, `color_tag`, and `pinned`), and pre-order panes with dimensions, CWD, profile ID, alt-screen state, unread/attention flags, and `OSC 133` / `OSC 9;4` / `OSC 7501` status. The Floating Scratchpad Terminal is excluded in v1.

```powershell
harbor.exe ctl ls --json
```

### `new`

Creates a new regular tab and returns `tab_id`, `pane_id`, and `session_id`.

```powershell
harbor.exe ctl new --group 1 --profile pwsh --dir C:\work\harbor --json
```

- `--group <id>`: place the tab inside an existing tab group (optional).
- `--profile <id>`: launch using a configured named session profile (optional).
- `--dir <abs-path>`: validated absolute existing directory (optional).

### `split`

Splits the resolved target pane and returns the newly created `tab_id`, `pane_id`, and `session_id`.

```powershell
harbor.exe ctl split --pane 2 --direction vertical --dir C:\work\harbor --json
```

- `--pane <id>`: target pane to split (optional).
- `--direction horizontal|vertical`: split axis (default `horizontal`; `-h` is reserved for `--help`).
- `--profile <id>`: optional named session profile.
- `--dir <abs-path>`: optional validated absolute existing directory.

### `send`

Delivers text or a named key strictly to the single resolved target pane. `ctl send` ignores `Broadcast Input` even when broadcast mode is active on the tab, and bypasses GUI multiline-paste confirmation (protected by same-user local Named Pipe isolation).

```powershell
harbor.exe ctl send --pane 2 --enter "echo hello"
echo "git status" | harbor.exe ctl send --pane 2 --stdin --enter
harbor.exe ctl send --pane 2 --key ctrl+c --json
```

- `--pane <id>`: target pane (optional).
- `--stdin`: read UTF-8 payload from stdin (mutually exclusive with positional text).
- `--enter`: append `\r` after payload.
- `--no-paste`: write raw bytes instead of bracketed-paste framing when bracketed paste mode is enabled.
- `--key <name>`: send a named key (`enter`, `tab`, `esc`/`escape`, `backspace`, `up`, `down`, `left`, `right`, `home`, `end`, `pageup`, `pagedown`, `ctrl+<a-z>`). Cannot be combined with text, `--stdin`, `--enter`, or `--no-paste`.
- Use `--` before positional text starting with `-`.

### `capture`

Captures read-only plain UTF-8 text from the resolved target pane without mutating visual selection, prompt navigation focus, or viewport scroll offset. Plain output writes the captured text directly to stdout; `--json` wraps it with `pane_id`, `session_id`, `mode`, `lines`, and `text`.

```powershell
harbor.exe ctl capture --pane 2
harbor.exe ctl capture --pane 2 --lines 100 --json
harbor.exe ctl capture --pane 2 --last-command --json
```

- Default: visible viewport text.
- `--lines <N>`: trailing `N` lines including retained primary scrollback (clamped to available rows; visible viewport only on alternate screen).
- `--last-command`: latest retained `OSC 133` command output. Exits `1` if no command output is tracked or the pane is in alternate screen.
- `--lines` and `--last-command` are mutually exclusive (exit `2`).

### `focus`

Updates authoritative server tab/pane focus, expands a collapsed parent tab group, unmaximizes if targeting another pane in a maximized tab, and clears `unread` and `needs_attention`. Sends `FocusWindow` only when a GUI client is already attached; never auto-spawns `harbor.exe` when headless.

```powershell
harbor.exe ctl focus --pane 2 --json
harbor.exe ctl focus --tab 1 --json
```

### `tab`

Updates manual title, preset color tag, and/or close-protection pin state on a single regular tab. Valid mutations apply server-side title normalization and container-scoped pin-to-top ordering, mark `workspace-state.json` dirty when persistence is enabled, and push updated topology to attached GUI clients.

```powershell
harbor.exe ctl tab --tab 1 --title "API Server" --color green --pin --json
harbor.exe ctl tab --pane 2 --clear-title --clear-color --unpin
```

- `--tab <id>` / `--pane <id>`: target selector (mutually exclusive; defaults to `$HARBOR_PANE_ID`, then the active tab).
- `--title <text>` / `--clear-title`: set or clear the custom title (mutually exclusive; empty/whitespace-only `--title` exits `2`; server strips control chars, trims whitespace, and caps length at 120 characters).
- `--color <red|orange|yellow|green|cyan|blue|purple>` / `--clear-color`: set or clear the preset color tag on an **ungrouped** tab (mutually exclusive; unknown colors exit `2`; grouped tabs inherit their group's color tag, so color updates on grouped tabs return exit code `1`).
- `--pin` / `--unpin`: pin or unpin the tab (mutually exclusive).
- At least one mutation flag is required; missing mutation flags or conflicting pairs exit with code `2`.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Success |
| `1` | IPC, server, or runtime error (e.g., server not running, unknown pane, missing `OSC 133` output) |
| `2` | CLI usage or argument error |

On error, diagnostics are written to stderr and stdout remains empty.

## Current v1 exclusions

- No unauthenticated remote TCP listener (local Windows Named Pipe only).
- Floating Scratchpad Terminal sessions are excluded from `ctl` v1.
- `capture` emits plain UTF-8 text only (no `--ansi` SGR escape output).
- No separate `harbor.com` shim or `harbor-ctl.exe` binary.
