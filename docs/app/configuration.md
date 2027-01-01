# Configuration reference

English | [Chinese (zh-CN)](../zh-CN/app/configuration.md)

[Application guide](README.md) · [Command IDs and binding grammar](commands.md) · [Troubleshooting](troubleshooting.md)

Settings use TOML. Start with the [example file](../../config.example.toml) or the small example below; the example file includes customizations, not just built-in defaults.

## Configuration location

| Launch mode | Selected file |
| --- | --- |
| Installed or unmarked executable | `~/.harbor/config.toml`, where `~` is the resolved user home directory |
| Executable with adjacent **file** `harbor.portable` | `config.toml` beside that executable |

Selection occurs once at startup. The same retained path drives watching, manual reload, and diagnostics. Restart after adding/removing the marker to switch modes. Neither the working directory nor the active shell's directory selects the file. Portable mode does not fall back to the home configuration if its file is missing or invalid. Harbor's settings loader does not create directories or create/overwrite configuration files. Portable configuration isolation is not log/history isolation; see [releases](releases.md).

## Startup versus reload

| Condition | Startup | Manual or watched reload |
| --- | --- | --- |
| Missing file | Complete defaults, no error diagnostic | Keep current settings silently; do not reset to defaults |
| Unreadable file or malformed TOML | Complete defaults with diagnostic | Reject whole candidate |
| Invalid recognized ordinary field | Recover that field (or its table/unit below); keep valid unrelated fields | Reject whole candidate, even alongside valid edits |
| Any invalid color/palette field | Restore **entire** built-in palette | Reject whole candidate |
| Invalid binding shape, ID, key, duplicate, or conflict | Restore **all** default application bindings | Reject whole candidate |
| Unknown ordinary table/key | Ignore with warning | Ignore with warning; otherwise valid candidate may be accepted |

Unknown fields inside binding records/command tables are errors, not ignored keys. A valid reload is a **complete replacement document**, not a merge with the previous file: removing an option restores its default or inherited value.

Harbor watches the selected file by default and coalesces saves before reloading. Invalid intermediate saves do not replace accepted settings. Rewriting identical bytes does not trigger another attempt; use Ctrl+Shift+R to retry after a reload failure.

### When changes take effect

| Options | Accepted effect |
| --- | --- |
| `appearance.*`, `cursor.*`, `history.*`, `font.*`, `colors.*`, `keybindings.*` | Live for applicable existing and future terminal/application resources |
| `shells.<id>.*` | Reusable catalog for `[shell]` and `[profiles.<id>]`; affects **new sessions only** after reload; not listed directly in the Profile Chooser |
| `shell.shell`, `shell.program`, `shell.args`, `shell.extra_args`, `shell.environment`, `shell.directory`, `shell.integration` | First startup child, then **new sessions only** after reload; existing children are unchanged |
| `profiles.<id>.*` | Accepted **named-launch policy only**; updates the shared chooser; no effect on ordinary launches or existing children; Quick Save writes new/updated entries with explicit confirmation |
| `clipboard.osc52_write` | **Restart required**, including for new tabs in the running process |
| `clipboard.paste_image_path` | **Live** for future `terminal.paste` invocations |
| `gpu.preference` | **Client window restart required** (applied when `harbor.exe` creates its window; validated atomically on live reload without restarting `harbor-server`) |
| `editor.program`, `editor.args` | **Live** for future `shell.open-output-in-editor` invocations |
| `workspace.restore_session` | Cold-start restoration; enabling live marks the current workspace dirty for persistence, disabling cancels pending saves |
| Portable marker/path choice | **Restart required**; not a TOML setting |

Live `[font]` and `[font.ui]` changes apply independently without restarting shells. Terminal font changes rebuild terminal rendering resources and grid metrics (resizing can reflow primary-buffer text or clip alternate-screen content; retained history is bounded). UI font changes update widget/chrome rendering and layout independently; the terminal viewport resizes only if chrome bounds change. If a font or resize change fails, inspect the diagnostic before continuing.

## Font options

Terminal content uses top-level `[font]`; application UI / chrome (tab rail, command palette, search bar, notifications, popups) uses `[font.ui]`:

| Option | Type / accepted values | Default | Startup invalid-value recovery |
| --- | --- | --- | --- |
| `font.family` | Nonempty trimmed string without NUL; requested system family, not a font-file path | Omitted: Windows monospace primary selection | System selection |
| `font.size` | Finite integer/float, inclusive **6–144** (logical dp, scaled by monitor DPI) | `16.0` | `16.0` |
| `font.fallback` | Array of nonempty trimmed strings without NUL; ordered fallback families | `[]` | `[]` |
| `font.ui.family` | Nonempty trimmed string without NUL; requested system UI family | Omitted: OS default UI primary font | System UI selection |
| `font.ui.size` | Finite integer/float, inclusive **8–32** (logical dp) | `14.0` | `14.0` |
| `font.ui.fallback` | Array of nonempty trimmed strings without NUL; ordered fallback families | `[]` | `[]` |

Both surfaces resolve missing glyphs in order: configured primary family (or OS default when omitted) → configured `fallback` list in order (duplicates are deduplicated preserving first-seen order) → DirectWrite system fallback. Omitting `font.ui.family` while setting `font.ui.fallback` keeps the OS default UI primary font while adding fallback glyphs (for example, Nerd Font icons in tab titles).

Syntax, type, shape, or range errors recover per field at startup and reject the entire reload candidate atomically. Unavailable/uninstalled font family names in `family` or `fallback` emit a warning diagnostic and are skipped cleanly so startup and live reload still succeed across machines with different installed fonts. Missing-character fallback is separate from primary grid metrics. Direct font-file loading and per-profile font overrides are not supported.

## Cursor options

Top-level `[cursor]` configures default terminal cursor appearance and unfocused rendering independently of application chrome `[appearance]`:

| Option | Type / accepted values | Default | Startup invalid-value recovery |
| --- | --- | --- | --- |
| `cursor.shape` | `"block"`, `"underline"`, or `"bar"` | `"block"` | `"block"` |
| `cursor.blink` | Boolean (`true` or `false`) | `true` | `true` |
| `cursor.unfocused` | `"hidden"` or `"hollow"` | `"hidden"` | `"hidden"` |

Unknown keys under `[cursor]` are errors. Startup recovers invalid fields independently with diagnostics; manual and watched live reload reject the entire candidate atomically.

Like terminal colors (`OSC 10/11/12`), cursor style uses a baseline-plus-override model:

- New sessions initialize from `cursor.shape` and `cursor.blink` with no active override.
- `DECSCUSR 1–6` (`CSI 1..=6 SP q`) sets an explicit application/shell override.
- Both `DECSCUSR 0` (`CSI 0 SP q`) and omitted-parameter `CSI SP q`, as well as `RIS` (`ESC c`), clear any explicit override and restore the configured `cursor.shape` and `cursor.blink`.
- Live reload updates the reset baseline across active and saved/parked primary and alternate buffers: buffers without an active `DECSCUSR 1–6` override adopt the new baseline immediately, while buffers with an active override preserve it until `DECSCUSR 0`, `CSI SP q`, or `RIS`.
- `DECRQSS` (`DCS $ q SP q ST`) reports the canonical `1–6` code for the currently effective cursor style.
- `cursor.unfocused = "hollow"` draws a steady (non-blinking) hollow outline rectangle for unfocused panes without scheduling idle blink wakeups; `"hidden"` keeps unfocused cursors hidden.

## GPU options

Top-level `[gpu]` configures startup GPU adapter selection for the `harbor.exe` client window:

| Option | Type / accepted values | Default | Startup invalid-value recovery |
| --- | --- | --- | --- |
| `gpu.preference` | `"auto"`, `"low-power"`, or `"high-performance"` | `"auto"` | `"auto"` |

- `"auto"` (default) uses DXGI display-output affinity on Windows DX12: Harbor inspects the monitor currently hosting the window and selects the compatible hardware adapter driving that monitor (keeping iGPU-driven internal laptop displays on the integrated GPU without waking the dGPU, and selecting the discrete GPU on dGPU-connected displays to avoid cross-adapter frame copies). If no compatible hardware output matches (such as virtual/RDP displays), Harbor falls back to default adapter selection and then software rendering (WARP).
- `"low-power"` and `"high-performance"` pass `PowerPreference::LowPower` / `HighPerformance` explicitly, falling back cleanly if unavailable.
- The `HARBOR_GPU_PREFERENCE` environment variable (`auto`, `low-power`, `high-performance`, case-insensitive) overrides `config.toml` at startup; invalid environment values warn and fall back to `config.toml`.
- Unknown keys under `[gpu]` are errors. Startup recovers invalid fields independently; manual and watched live reload validate `[gpu]` atomically and take effect when a new `harbor.exe` window starts (no runtime device hot-swap when dragging across monitors).

## History limits

| Option | Type / accepted values | Default | Startup invalid-value recovery |
| --- | --- | --- | --- |
| `history.max_rows` | Integer, inclusive **0–16000**, physical history rows | `4000` | `4000` |
| `history.max_bytes` | Integer, inclusive **0–16777216**, UTF-8 source-content bytes | `4194304` (4 MiB) | `4194304` |

The caps are independent **per session**, not shared between tabs. Zero is a zero allowance, never unlimited. Negative, fractional, wrong-type or over-maximum values are invalid. Startup recovers each invalid field independently (a non-table `history` restores both defaults); manual/watched reload rejects the whole candidate.

Only primary scrollback counts, including primary history saved behind an alternate screen. Live viewport and alternate-screen text are excluded. Counted source text includes multibyte characters, admitted combining/variation-selector/ZWJ suffixes and retained spaces, but not wide continuation slots or unwritten tail padding. These bytes are **not allocated memory**: grid/metadata capacity, temporary preparation, native fonts and GPU storage are separate costs. The calibrated defaults/maxima are recorded in [ADR 0075](../../.grimoire/adr/0075-calibrated-history-and-text-unit-limits.md); no unlimited history or process/GPU ceiling is promised. To retain the historical row allowance, set `max_rows = 1000`.

Exceeding either cap evicts the **oldest whole physical rows** until both hold; ordinary text units are not split to fit bytes. Output and primary resize/reflow enforce the same caps, so width/height/font changes can cause eviction even without new output. Alternate resize stays rectangular without scrollback, and existing ConPTY live-primary geometry policy remains in effect.

Accepted manual or watched changes apply to active/hidden existing sessions, saved primary and future sessions without recreating terminals or PTYs. Shrink evicts immediately upon successful complete acceptance; later growth cannot restore discarded text. A rejected candidate never installs its smaller budget. If native geometry compensation itself fails, diagnostics identify recovery-needed sessions: old settings/budgets remain accepted, but ordinary bounded geometry recovery may still reflow/evict/clip content, not restore the previous geometry or text.

## Reusable shell definitions

Define shared executables once under `[shells.<id>]` and reference them by ID from `[shell]` or `[profiles.<id>]` via `shell = "<id>"`:

```toml
[shells.pwsh]
program = "pwsh.exe"
args = ["-NoLogo"]

[shells.pwsh.environment]
HARBOR_SHELL_BASE = "1"
```

The table key `<id>` follows the same identity grammar as profiles: nonempty ASCII letters, digits, `_`, and `-`.

| Option | Type / accepted values | Default | Startup invalid-value recovery |
| --- | --- | --- | --- |
| `shells.<id>.program` | Nonempty trimmed executable string without NUL (**required**) | — | Exclude shell definition with error diagnostic |
| `shells.<id>.args` | Array of strings without NUL | `[]` | Exclude shell definition with error diagnostic |
| `shells.<id>.environment` | String-to-string literal table following the environment rules below | Empty map | Exclude shell definition with error diagnostic |

- `[shells.<id>]` forbids `directory` (directories belong to launch configurations), forbids shell-to-shell chaining (`shell`), and rejects any unknown key as an error.
- An invalid `[shells.<id>]` entry is excluded at startup with a secret-free diagnostic and rejects the **entire** candidate atomically on manual or watched reload.
- `[shells.<id>]` is a reusable definition catalog only and is **not** listed directly in the Profile Chooser. Define `[profiles.<id>]` entries referencing `shell = "<id>"` for user-facing quick-launch presets.

## Shell launch options

| Option | Type / accepted values | Default | Startup invalid-value recovery |
| --- | --- | --- | --- |
| `shell.shell` | Valid `<id>` referencing `[shells.<id>]`; mutually exclusive with `shell.program` | Omitted: use `shell.program` or platform fallback | Platform fallback (`program = None`, `args = []`); keep valid `directory` and `environment` |
| `shell.program` | Nonempty trimmed executable string; mutually exclusive with `shell.shell` | Omitted: platform shell fallback | Platform fallback |
| `shell.args` | Array of strings, passed as individual arguments; replaces `shells.<id>.args` when `shell` is set (`[]` clears) | `[]` (or `shells.<id>.args` when `shell` is set) | No arguments |
| `shell.extra_args` | Array of strings appended after `shells.<id>.args`; requires `shell.shell` and is mutually exclusive with `shell.args` | Omitted | Ignore `extra_args` (or no arguments if conflicting with `args`) |
| `shell.environment` | String-to-string table with rules below; overrides/extends `shells.<id>.environment` when `shell` is set | Empty override map over inherited environment (or shell base), with protected `TERM` | Discard the entire invalid map; inheritance/protected `TERM` remain |
| `shell.directory` | Nonempty literal path without NUL (`~` / `~/...` / `~\...` expand to user home); must resolve to an accessible existing directory | Omitted: user home directory `~` (process directory fallback if unavailable) | Default directory (`~` or process fallback) |
| `shell.integration` | Boolean (`true` / `false`) enabling automatic shell integration injection (`pwsh`/`powershell.exe`, `cmd.exe`, WSL `bash`/`zsh`/`fish`, Git Bash) without editing user profiles | `true` | `true` with diagnostic on startup; rejects live reload atomically |
| `shell.exit_behavior` | String: `"close"`, `"hold"`, or `"hold_on_error"` controlling whether exited panes close or stay visible for inspection and one-key restart | `"close"` | `"close"` with diagnostic on startup; rejects live reload atomically |

If a configured program (standalone or resolved from `[shells.<id>]`) fails to start, Harbor tries default shells without that program's arguments (`LegacyFallback`). With no configured program, arguments apply to the selected default. See [getting started](getting-started.md#1-launch-on-windows) for the order.

Environment overrides affect new shells only, never Harbor or already-running shells. Child processes receive `TERM_PROGRAM=Harbor` and `TERM_PROGRAM_VERSION` by default (overriding values inherited from any parent terminal); explicit overrides via `[shells.<id>.environment]`, `[shell.environment]`, or `[profiles.*.environment]` replace these defaults, while `TERM` must stay `xterm-256color` regardless of name casing. Windows names are case-insensitive; conflicting spellings within the same table reject that map. When a launch configuration references `[shells.<id>]`, launch-level `environment` extends and overrides the shell's base `environment`: on Windows, cross-layer matching is case-insensitive so the launch-level key spelling and value replace the shell-level key without creating duplicates. Names must be nonempty, without `=` or NUL; values must not contain NUL. An empty string sets an empty value rather than deleting the variable. Removing an override restores inheritance in later children; deleting inherited variables is not supported. `$VAR`, `%VAR%`, and shell expressions remain literal. Review logs before sharing: shell arguments and unrelated events may contain sensitive data.

Leading `~`, `~/...`, and `~\...` expand to the current user's home directory (`~user` is not expanded). Other relative directories resolve against the selected **configuration file's parent**, not Harbor's launch directory, active-tab directory, or OSC 7 metadata. Paths are otherwise literal; no shell/environment expansion is provided. If a directory disappears, creating a new session fails rather than launching elsewhere. Restore it and retry; existing sessions remain intact.

## Named profile launch contract

Named profiles are accepted future-launch policy. Choose **New from profile…** in the tab rail (down-chevron in compact mode), or **New session from profile…** in the command palette. Both open the same second-level chooser; ordinary startup/New tab/Ctrl+T still use `[shell]`. To save a running session as a reusable named profile, use the Quick Save command in the Command Palette (`Ctrl+Shift+P`), which opens a summary-first review before writing to `config.toml`.

```toml
[profiles.work]
name = "Work"
program = "pwsh.exe"
args = ["-NoLogo", "-NoProfile"]
directory = "projects" # existing directory, relative to this configuration file

[profiles.work.environment]
HARBOR_EXAMPLE = "literal value"
```

The `work` table key is the stable identity: nonempty ASCII letters, digits, `_` and `-`. Editing `name` does not change it. Names are trimmed, nonempty, control-free and unique (case-sensitive). `name` is required, along with **exactly one** of `program` or `shell = "<id>"` (mutually exclusive). When `shell` is set, omitting `args` and `extra_args` reuses `shells.<id>.args`, `args = [...]` replaces them (`[]` clears), and `extra_args = [...]` appends to them (`args` and `extra_args` are mutually exclusive; `extra_args` without `shell` is an error). `directory` and `environment` follow the shell field types and literal/environment rules above (including cross-layer launch-over-shell `environment` merging, `~` / `~/...` / `~\...` expansion on `directory`, NUL rejection, and protected `TERM`; project preset directories do not expand `~`). Optional `integration` (`true` / `false`) overrides `[shell].integration` for that profile (when omitted, it inherits `[shell].integration`; `[shells.<id>]` does not accept `integration`). Optional `exit_behavior` (`"close"`, `"hold"`, or `"hold_on_error"`) overrides `[shell].exit_behavior` for that profile (when omitted, it inherits `[shell].exit_behavior`); live reload applies only to subsequent exits without retroactively closing already-held panes. Project presets (`[profiles.<id>.project]`) forbid `shell` and `extra_args` and skip automatic integration at launch. Quick Save continues writing standalone profiles and preserves `[shells]` tables and comments. Profiles do not inherit other `[shell]` launch fields or other profiles. Unsupported profile fields are errors.

An invalid profile is unavailable at startup, with a diagnostic; it never becomes a partially recovered alternative recipe. Any invalid profile rejects the **whole** live candidate, including otherwise valid live fields. Accepted add/edit/remove replaces the complete future catalog. Existing children and their recorded launch facts are not rewritten.

A typed named launch resolves the current accepted identity, never a cached recipe. Its directory precedence is explicit absolute launch directory → configured profile directory → target tab group's `default_directory` (when launching inside a group) → usable local source-session `OSC 9;9` / `OSC 7` directory → user home directory `~` (falling back to Harbor's process directory only if home is unavailable). Explicit/configured invalid or disappearing directories fail rather than falling through. A failed named executable starts **no substitute shell** and leaves existing sessions intact. Restore the directory/executable and a later request may succeed.

`OSC 9;9` and `OSC 7` interpretation is explicit Host policy, not parser-driven `chdir`. The Host converts already-decoded drive URI paths such as `/C:/project name` (original URI: `file:///C:/project%20name`) or raw `OSC 9;9` paths (no percent-decoding; optional matching outer double quotes) to native paths. Empty authority, `localhost` and OS-reported local computer names are eligible; controlled local reparse points (OneDrive cloud placeholders, local junctions, and local symlinks) are canonicalized and verified via `GetFinalPathNameByHandleW` with handle-identity checking to stay on a local non-mapped DOS volume, while retaining the validated logical path for user-facing naming such as hover-merge group creation. Remote authorities, non-WSL UNC/device forms, and mapped network drives are not inherited (and `resume-records.json` keeps strict reparse-point rejection). Allowlisted `\\wsl.localhost\<distro>[...]` / `\\wsl$\<distro>[...]` paths are used solely with `wsl.exe --cd` (never treated as local Win32 directories), and WSL `OSC 7` Linux absolute paths accept empty, `localhost`, or OS-reported local computer name authorities. Missing/reset/malformed or unusable metadata cannot defeat a higher-priority directory, and Harbor never rewrites user PowerShell/bash profile files or requires `scripts/shell/harbor-project.ps1` for standard `OSC 9;9` / `OSC 7` emitters. No global cwd/environment changes or runtime shell/environment scraping are performed.

`Terminal::launch_provenance()` exposes the successful selected program, arguments and initial directory for the later save-flow implementation, including real legacy fallback facts rather than a display title. It remains unchanged after reloads, OSC updates and commands in the child. This is not a snapshot of the running shell's current process state.

## Application appearance

| Option | Type / values | Default | Startup invalid-value recovery |
| --- | --- | --- | --- |
| `appearance.mode` | String: `"system"`, `"dark"`, `"light"`, `"high-contrast"` | `"system"` | `"system"` |
| `appearance.reduced_transparency` | String `"system"` or boolean (`true` / `false`) | `"system"` | `"system"` |
| `appearance.reduced_motion` | String `"system"` or boolean (`true` / `false`) | `"system"` | `"system"` |

`[appearance]` controls built-in application chrome presets (`system` following Windows app mode and High Contrast, `dark` Glacier dark glass, `light` day-mode glass, and `high-contrast` opaque chrome) and accessibility fallbacks across the tab rail, command palette, search bar, confirmations, and window backdrop. `[appearance]` never accepts raw blur, refraction, or rim parameters, and it stays isolated from terminal palettes under [`[colors]`](#terminal-colors).

When `mode`, `reduced_transparency`, or `reduced_motion` is `"system"`, Harbor reads the corresponding Windows preferences at startup and responds live to Windows `WM_SETTINGCHANGE` notifications (`AppsUseLightTheme`, `EnableTransparency`, `SPI_GETHIGHCONTRAST`, and `SPI_GETCLIENTAREAANIMATION`). When `high-contrast` or `reduced_transparency` is active, both the window compositor backdrop and in-window glass overlays fall back to opaque solid surfaces with clear borders and focus rings; when `reduced_motion` is active, decorative motion and caret blink transitions are suppressed.

Effective appearance follows the precedence: Command Palette in-memory session override → `[appearance]` in `config.toml` → Windows system setting. Switching presets or toggles from the [Command Palette](commands.md#command-palette) updates the running window immediately without writing `config.toml`; reloading `config.toml` or restarting Harbor clears the temporary session override back to the persisted baseline.

Invalid recognized `[appearance]` field values recover independently to `"system"` at startup and reject the entire candidate atomically on reload. Unknown keys inside `[appearance]` emit warnings and are ignored; a non-table `appearance` recovers all `[appearance]` defaults at startup and rejects live reloads.

## Terminal colors

All color strings accept exactly `#RRGGBB` or `#RRGGBBAA`; six digits mean opaque. Omitted fields retain their built-in defaults. Colors configure terminal content, **not** application chrome light/dark presets (configured under [`[appearance]`](#application-appearance)).

| Option | Type / range | Built-in default |
| --- | --- | --- |
| `colors.foreground` | Color string | `#CDD6F4` |
| `colors.background` | Color string | RGB `#1E1E2E`, alpha **0.85** |
| `colors.background_opacity` | Finite integer/float, **0–1** inclusive | Omitted: retain effective background alpha |
| `colors.cursor` | Color string | `#F5E0DCCC` (alpha 0.8) |
| `colors.selection` | Color string | `#89B4FA38` (alpha ~0.22) |
| `colors.selection_foreground` | Color string (optional) | Omitted: preserve syntax colors with automatic contrast protection |
| `colors.normal.<name>` | Color string; names below | ANSI slots 0–7 |
| `colors.bright.<name>` | Color string; names below | ANSI slots 8–15 |

| `<name>` | Normal | Bright |
| --- | --- | --- |
| `black` | `#45475A` | `#585B70` |
| `red` | `#F38BA8` | `#F38BA8` |
| `green` | `#A6E3A1` | `#A6E3A1` |
| `yellow` | `#F9E2AF` | `#F9E2AF` |
| `blue` | `#89B4FA` | `#89B4FA` |
| `magenta` | `#F5C2E7` | `#F5C2E7` |
| `cyan` | `#94E2D5` | `#94E2D5` |
| `white` | `#BAC2DE` | `#A6ADC8` |

`background_opacity`, when present, overrides the hex background's alpha. With neither background setting, alpha is 0.85; explicitly setting `background = "#1E1E2E"` without opacity makes it **opaque**. Indexed slots 16–255 use the built-in color cube/grayscale; there is no TOML extended-slot table. Without a working compositor backdrop, the host's opaque fallback still applies.

Reload updates the session palette's reset colors. Colors changed by a terminal program through OSC 4/10/11/12 remain overridden until the program resets them with OSC 104/110/111/112. New sessions use the configured colors, not another session's overrides.

## Clipboard policy

| Option | Type / values | Default | Startup invalid-value recovery |
| --- | --- | --- | --- |
| `clipboard.osc52_write` | String: `"allow"`, `"deny"`, `"confirm"` | `"allow"` | `"allow"` |
| `clipboard.paste_image_path` | Boolean (`true` / `false`) | `true` | `true` |

`clipboard.osc52_write` controls terminal-program-requested OSC 52 **system clipboard writes/clears**, not terminal paste or search-field editing. Requests require an active, live, foreground session. `confirm` authorizes one request, not future writes. Clipboard reads are denied; decoded UTF-8 payload is limited to 4 MiB. Restart Harbor after changing `clipboard.osc52_write`.

`clipboard.paste_image_path` enables text-first fallback on `terminal.paste` (`Ctrl+V`): when the clipboard contains no text and holds an image, Harbor writes a lossless PNG into a bounded, current-user-DACL temporary directory (`%TEMP%\harbor\clipboard-images` in Installed mode, `<exe-dir>\tmp\clipboard-images` in Portable mode, isolated under `instances/<instance-key>/` for dev/named instances) and injects the shell-escaped path. Remote SSH sessions refuse image injection before writing a temporary file. Quota (`50` files / `128 MiB` FIFO), per-image limits (`128 MiB` raw RGBA / `32 MiB` PNG), and `24h` TTL cleanup (on startup and before each write; no wipe on clean exit) are fixed internal bounds.

## External editor

| Option | Type / values | Default | Startup invalid-value recovery |
| --- | --- | --- | --- |
| `editor.program` | Nonempty string without NUL or line breaks (required when `[editor]` is present) | Omitted: falls back to `$VISUAL` → `$EDITOR` → `notepad.exe` | Falls back to `$VISUAL` → `$EDITOR` → `notepad.exe` |
| `editor.args` | Array of strings without NUL | `[]` | Falls back to `$VISUAL` → `$EDITOR` → `notepad.exe` |

`shell.open-output-in-editor` exports plain reflow-normalized UTF-8 text (no ANSI escapes or header) from the tracked OSC 133 command output or visible viewport fallback to a temporary `.txt` snapshot and spawns the resolved editor directly with structured arguments (no shell string interpolation). Resolution order is `[editor]` → `$VISUAL` → `$EDITOR` → Windows `notepad.exe`. In `editor.args`, literal `{path}` tokens are replaced with the snapshot path; otherwise the snapshot path is appended as the final argument. Windows `.cmd` / `.bat` batch shims (such as `code.cmd`) are rejected with a non-blocking notice—configure the underlying `.exe` path instead. Snapshots live in a bounded, current-user-DACL directory (`%TEMP%\harbor\editor-snapshots` in Installed mode, `<exe-dir>\tmp\editor-snapshots` in Portable mode, isolated under `instances/<instance-key>/` for dev/named instances) with fixed internal limits (`16 MiB` per snapshot, `50` files / `128 MiB` FIFO quota, `24h` TTL cleanup on startup and write, retained across clean exit so detached editors can keep reading).

## Program resume policy (`OSC 7577`)

| Option | Type / values | Default | Startup invalid-value recovery |
| --- | --- | --- | --- |
| `resume.policy` | String: `"confirm"`, `"allowlist"`, `"deny"` | `"confirm"` | `"confirm"` |
| `resume.allow_elevated` | Boolean (`true` / `false`) | `false` | `false` |
| `resume.trusted_programs` | Array of strings or `{ program = "...", allowed_args = [...] }` tables | `[]` | `[]` |

`[resume]` governs Harbor's **OSC 7577 Program Resume Protocol (v0.6)** support for local Windows sessions (excluding SSH and WSL):

- `"confirm"` (default) injects a fresh per-PTY `OSC7577_TOKEN`, persists verified records crash-safely to `resume-records.json`, and presents them for explicit confirmation on restart/attach (or via `app.resume-sessions` in the Command Palette).
- `"allowlist"` automatically resumes persisted records matching an explicit `trusted_programs` entry when they contain no suspected credential arguments, pass elevation/SID checks, and have a valid working directory. Unmatched or credential-bearing records still require confirmation.
- `"deny"` disables token injection and automatic resumption.
- When Harbor runs elevated (Administrator) and `allow_elevated = false`, token injection and automatic resumption are disabled.
- `resume-records.json` is written atomically on every change with a current-user-only Windows DACL (reparse points rejected, owner SID verified on load) and isolated alongside `tab-groups.json` (`~/.harbor/resume-records.json`, `<exe-dir>/resume-records.json` in Portable mode, or `~/.harbor/instances/<instance-key>/resume-records.json` for dev/named instances).
- Resumed commands execute verbatim inside an interactive `pwsh` 7.3+ shell (`$PSNativeCommandArgumentPassing = 'Standard'`), refuse `.cmd`/`.bat` shims, stay open in the shell after exit, and abort without fallback if an explicit reported `cwd` is missing. Failed launches are removed and never retried automatically.
- Invalid recognized `[resume]` fields recover independently at startup and reject live reloads atomically. Unknown keys warn and are ignored. Harbor never modifies `config.toml` automatically.

## Keybinding options

`[keybindings.<namespace>.<command>]` takes `bindings`, an array of records containing `modifiers` (array of strings) and `key` (string). Omitted command tables keep built-in defaults; `bindings = []` unbinds; records replace rather than append to a command's defaults. Accepted changes are live. See the complete [command inventory, grammar, and context rules](commands.md).

## Vertical tab groups and state isolation

Vertical tab groups organize tabs in the vertical rail with collapsible headers, optional per-group `default_directory`, and opt-in persistence across `harbor-server` restarts.

- **Directory precedence for splits and tabs created inside a group:**
  - **Splitting a pane in the same tab:** ordinary default-shell tabs follow the latest accepted `[shell]` after hot reload; Named Session Profiles resolve the current accepted profile with `ExecutablePolicy::Strict` and propagate `profile_id` (falling back to `[shell]` if removed); one-shot Project Recipes and `OSC 7577` resumed sessions never clone `-Command`/`-lc` args (spawning clean `pwsh.exe -NoLogo` for `LocalPwsh`, clean `wsl.exe --distribution <distro>` for `Wsl`, or default `[shell]` for `Ssh` and resumed sessions). Directory precedence: source/active pane validated CWD (including WSL `--cd` and Git Bash `/c/...` translation, even when `[shell].directory` is configured) → owning `TabGroup.default_directory` (if in a group; fails visibly if invalid) → source `initial_directory` (only when ungrouped or owning group has no `default_directory`, and still valid locally) → `[shell].directory` → user home directory `~` (process directory fallback). Git Bash `/c/...` path translation applies symmetrically across split, same-group new tab, and hover-merge (`CreateFromTabs`).
  - **Creating a new tab in the active tab's own group (`Ctrl+T` or that group's `+`):** active pane validated local `OSC 9;9` / `OSC 7` directory → `TabGroup.default_directory` → `[shell].directory` → user home directory `~` (process directory fallback).
  - **Creating a new tab in an empty or non-active group (`+` on another group):** `TabGroup.default_directory` → `[shell].directory` → user home directory `~` (does not inherit another group's active-pane CWD).
  - **Ungrouped `NewTab` (`Ctrl+T` when active tab is ungrouped):** `[shell].directory` → user home directory `~` (process directory fallback).
  - When no valid CWD applies and an explicit `TabGroup.default_directory` is invalid or missing, launch fails visibly rather than silently falling through to `[shell].directory`. Expanding `~` / `~/...` / `~\...` works in `TabGroup.default_directory`, and relative paths resolve against the same parent directory as the active `config.toml`.
- **Isolated persistence (`tab-groups.json`):** Harbor **never mutates `config.toml`** when tab groups are created, edited, collapsed, or persisted. Only groups with persistence enabled are saved atomically to `tab-groups.json` alongside the active configuration scope (`~/.harbor/tab-groups.json` in Installed mode, or `<exe-dir>/tab-groups.json` in Portable mode). Only group definitions (name, optional `default_directory`, collapsed state, and relative rail order) are restored across daemon restarts—old terminal tabs and processes are not resurrected automatically.
- **Window geometry persistence (`window-state.json`):** Harbor automatically remembers the last closed window's normal (restored) position, size, and maximized state in a dedicated `window-state.json` file without mutating `config.toml` or adding a configuration toggle. It follows the same isolation layout as `tab-groups.json` (`~/.harbor/window-state.json` in Installed mode, `<exe-dir>/window-state.json` in Portable mode, and `~/.harbor/instances/<instance-key>/window-state.json` for non-portable dev/named instances). On reopen (including tray double-click, tray "Open / Focus", or a fresh launch), Harbor validates the saved bounds against connected monitors, work areas, and DPI scaling so windows never reopen off-screen or minimized; missing or malformed files fall back silently to default placement (`1200×600` logical size).

## Workspace layout restoration (`[workspace]`)

| Option | Type / accepted values | Default | Startup invalid-value recovery |
| --- | --- | --- | --- |
| `workspace.restore_session` | Boolean (`true` / `false`) | `false` | `false` |

Workspace layout restoration is **opt-in and disabled by default** so cold startup opens a fresh default tab unless explicitly enabled:

```toml
[workspace]
restore_session = true
```

- **Hot reattach vs. cold-start restoration:** Closing the `harbor.exe` window while `harbor-server.exe` remains running continues to hot-reattach to live terminal sessions without touching disk restoration. Saved layout restoration runs only once when `harbor-server.exe` cold-starts with no active sessions.
- **Isolated `workspace-state.json` storage:** Snapshots are written atomically as versioned JSON (`version: 1`) beside `tab-groups.json` without mutating `config.toml` (`~/.harbor/workspace-state.json` in Installed mode, `<exe-dir>/workspace-state.json` in Portable mode, and `~/.harbor/instances/<instance-key>/workspace-state.json` for non-portable dev/named instances). Window geometry remains client-owned in `window-state.json`.
- **Persistence cadence:** While `restore_session = true`, topology and validated local CWD changes coalesce through a debounced save (750 ms) and flush synchronously on clean server shutdown (`TrayQuit` / `Shutdown`). Plain PTY output does not trigger writes. Closing the last tab writes an empty snapshot so the next cold start opens a fresh default tab.
- **Reconciliation with `tab-groups.json`:** Persistent groups loaded from `tab-groups.json` are matched by group ID and never duplicated. Temporary groups that still own open tabs are restored alongside `rail_order`, active tab, focused/maximized pane, and binary split tree axes/ratios.
- **Safe fallbacks:** Missing or inaccessible saved CWDs fall back in order: `group.default_directory` → `[shell].directory` → user home `~`. Missing `profile_id` entries preserve the pane slot and split tree, launch the default `[shell]`, and emit a non-blocking notice. Missing files fall back silently to a fresh default tab; unreadable or malformed files log a warning and fall back cleanly.
- **Security invariants and #292 boundary:** Harbor never persists resolved environment variables, secrets, or command history in `workspace-state.json`, and always resets `broadcast_input` to `false` on restore. The v1 schema reserves an optional opaque `resume` slot per pane for future layout-coupled integration (#250 + #292); standalone authenticated OSC 7577 program resumption is configured under `[resume]` using `resume-records.json`, while populated `resume` payloads in `workspace-state.json` remain ignored.

## Auto-update (`[update]`)

| Option | Type / accepted values | Default | Startup invalid-value recovery |
| --- | --- | --- | --- |
| `update.channel` | `"auto"`, `"stable"`, or `"nightly"` | `"auto"` | `"auto"` |
| `update.check` | Boolean (`true` / `false`) | `true` | `true` |
| `update.check_interval_hours` | Integer `1..=720` | `24` | `24` |

```toml
[update]
channel = "auto"
check = true
check_interval_hours = 24
```

- Under `"auto"`, packaged `nightly` builds track `nightly` and packaged `stable` builds track `stable`.
- Local unbranded development builds (without an embedded release channel) skip automatic background checks by default while still supporting manual checks and switches from the Command Palette or system tray.
- Manual channel switches in the UI apply as a one-shot transition plus a session-scoped override and **never rewrite `config.toml`**. Invalid `[update]` values recover per field at startup and reject live reload atomically.

## Small complete example

This changes terminal size/opacity, adds a literal child variable, and moves New tab from Ctrl+T to Ctrl+N. Other omitted settings use defaults. It neither configures a profile nor changes UI fonts.

```toml
[font]
size = 22.0

[colors]
background_opacity = 0.9

[shell.environment]
HARBOR_EXAMPLE = "literal value"

[keybindings.app.new-tab]
bindings = [{ modifiers = ["ctrl"], key = "n" }]
```

Merge examples into one document without duplicate TOML table declarations. Save to the selected file and use [reload diagnostics](troubleshooting.md#configuration-did-not-change); an unnoticed syntax error at startup has different recovery semantics from a live rejection.

## Compatibility and non-mutating migration

Harbor **never automatically modifies, migrates, or rewrites** user `config.toml` files on startup, upgrade, or reload (in either home or `harbor.portable` locations). There is no `schema_version` field.

- Existing valid keys retain backward-compatible behavior across upgrades.
- Unknown or deprecated ordinary keys emit non-fatal warnings and are ignored while preserving the remaining valid settings.
- When a future release introduces a breaking configuration change, upgrade instructions and manual TOML migration steps are documented here and in [releases](releases.md). Back up `config.toml` before upgrading across releases.
