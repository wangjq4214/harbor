# Terminal Protocol Domain

Non-obvious Harbor terminal protocol policies and boundaries. Standard VT/CSI/ESC/OSC definitions and parser limits live in `docs/terminal/vt.md`, `docs/terminal/security.md`, and `crates/harbor-parser`.

### XTGETTCAP
- **Definition:** VT terminfo capability query (`DCS + q Pt ST`, semicolon-separated hex capability names). Harbor replies `DCS 1 + r Pt ST` for compile-time registry entries (`TN` = `xterm-256color`, `RGB` = `8/8/8`, `Co`/`colors` = numeric 256, `U8` = numeric 1 preferring Unicode line drawing in UTF-8 locales, legacy `u8` = name-only UTF-8 boolean, `Su` = styled-underline boolean) or `DCS 0 + r ST` when none match.

### Terminfo Capability Declaration
- **Definition:** Harbor's private compile-time `XTGETTCAP` case-sensitive name/value registry (not a host terminfo database). Legacy lowercase `u8` (name-only boolean) is distinct from ncurses numeric `U8` (Unicode vs. ACS line drawing in UTF-8 locales); see [ncurses user_caps(5)](https://invisible-island.net/ncurses/man/user_caps.5.html).
- **Relationships:**
  - belongs to XTGETTCAP

### Alternate-Screen Buffer Isolation
- **Definition:** `Screen` owns session state and the saved-primary/parked-alternate lifecycle; primary and alternate storage, cursor, pen, modes, hyperlinks, and anchors remain isolated as buffer-local leaves (no whole-`Screen` swaps). Pointer selections consume the authoritative transition while retaining independent ownership ([ADR 0102](./adr/0102-buffer-local-alternate-screen-ownership.md)). `CSI 3 J` remains buffer-local and cannot erase saved primary history from the alternate screen.

### OSC 8 Hyperlink
- **Definition:** Attribute opened by `OSC 8 ; params ; URI ST` and closed by an empty URI, resolved via a compact cell ID into a bounded, reachability-cleaned screen registry (over-limit opens are rejected, not truncated). Primary-button clicks request host activation without Ctrl only for `http`/`https`/`mailto`/`file`; parsing and rendering never fetch targets ([ADR 0034](./adr/0034-direct-click-host-activation-for-osc8-hyperlinks.md)).

### Implicit Terminal Link
- **Definition:** Visible-viewport-detected bare `http://`/`https://` URL (including visible soft-wrapped rows) without OSC 8 markup. Displays hover underline and pointer cursor only on Ctrl+hover and activates on Ctrl+Click; explicit `OSC 8 Hyperlink` takes precedence. Host authorization enforces the scheme allowlist and rejects remote `file:` URIs and UNC paths before opening ([ADR 0126](./adr/0126-implicit-ctrl-click-links-and-local-file-uri-policy.md)).
- **Relationships:**
  - references OSC 8 Hyperlink

### OSC Default Color Policy
- **Definition:** OSC 10/11/12 set/query default foreground/background/cursor RGB while preserving Harbor alpha and mirroring BEL/ST; OSC 110/111/112 reset RGBA. Successful configuration reload advances the reset baseline while preserving explicit OSC RGB overrides, alpha tracks the accepted config, and failed reloads change neither ([ADR 0059](./adr/0059-atomic-manual-reload-and-terminal-only-fonts.md)).
- **Relationships:**
  - references TOML User Settings
  - references Windows Acrylic Backdrop

### OSC Indexed Palette Policy
- **Definition:** Session-owned 256-entry (0–255) OSC 4 set/query and OSC 104 reset palette shared across primary/alternate buffers and preserved across alt-screen, `RIS`, `DECSTR`, and SGR reset ([ADR 0053](./adr/0053-bounded-session-osc-palette-policy.md)). Whole malformed requests have no mutation/reply; valid operations execute in order. Reload uses the same latest-accepted baseline and explicit RGB override policy as OSC Default Color Policy ([ADR 0059](./adr/0059-atomic-manual-reload-and-terminal-only-fonts.md)).
- **Relationships:**
  - references TOML User Settings

### VT Mouse Reporting
- **Definition:** Independent tracking (`?1003 > ?1002 > ?1000`) and encoding (`?1016 > ?1006 > ?1015 > ?1005 > legacy`) flags; encoding alone enables no tracking, and `RIS` clears flags. Legacy `CSI M` preserves effective tracking (not press-only `?9`) and suppresses 1-based coordinates >223; `?1016` reports content-relative physical pixels preserving sub-cell precision; horizontal wheel uses SGR 66/67. Tracked input outranks local selection/scrollback even without emitted bytes ([ADR 0055](./adr/0055-multi-encoding-mouse-reporting.md)).

### OSC 52 Host-Authorized Clipboard Write
- **Definition:** Terminal parsing emits typed requests without clipboard I/O; the host revalidates originating live session identity and strict main-window foreground eligibility before writing. Supports `c`/empty selection, standard base64, and UTF-8 without NUL up to a fixed 4 MiB decoded cap ([ADR 0048](./adr/0048-bounded-osc52-specific-clipboard-capacity.md)); reads remain denied. `allow` mode coalesces to the latest pending write per session; `confirm` uses the in-window liquid-glass overlay in `PopupSlot`, retaining one admitted request and rejecting extras ([ADR 0049](./adr/0049-osc52-confirmation-window-and-foreground-policy.md), [ADR 0111](./adr/0111-in-window-liquid-glass-confirmation-overlay.md)).
- **Relationships:**
  - references In-Window Confirmation Overlay

### Modern SGR Decoration Policy
- **Definition:** Independent underline style (`4:0`–`4:5`, `21` double underline keeping bold) and color (`58`/`59`), plus overline (`53`/`55`) painted on space cells as well as glyphs; OSC 8 fallback remains non-space single underline. Conceal (`8`/`28`) is foreground-only presentation, never redaction or disposable capacity. Verified `Su` is advertised via `XTGETTCAP` without changing `TERM` ([ADR 0051](./adr/0051-modern-sgr-decoration-and-blank-retention-policy.md), [ADR 0052](./adr/0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md)).
- **Relationships:**
  - references OSC 8 Hyperlink
  - references XTGETTCAP

### Kitty Keyboard Protocol
- **Definition:** Transport-gated progressive keyboard enhancement (`CSI > / < / = / ? u`) targeting all 5 Kitty flags (`1 | 2 | 4 | 8 | 16`), advertising only implemented bits and accepting only **Native Windows VT Input** (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and **direct WSL** (Classic Console Input and `tmux` unsupported; SSH `NOT RUN`). Primary and alternate buffers own separate bounded mode stacks cleared on `RIS`/session exit, while rich keyboard metadata flows across `harbor-widget`, `harbor-app`, `harbor-ipc` (introduced in `PROTOCOL_VERSION` 2), and `harbor-terminal` behind [Application Keybindings](./CONTEXT.md#application-keybindings) and [Confirmation Input Gate](./CONTEXT.md#confirmation-input-gate) ([ADR 0117](./adr/0117-transport-gated-kitty-keyboard-protocol.md)).
- **Relationships:**
  - references Alternate-Screen Buffer Isolation
  - references Application Keybindings
  - references Confirmation Input Gate
  - references Local IPC Transport

### Kitty Graphics Protocol
- **Definition:** Transport-gated static direct-transfer (`t=d`, `m=0/1`, `f=24/32/100`, `o=z`, `a=q/t/T/p/d`) Kitty APC graphics accepted strictly on **Native Windows VT Input** and **direct WSL** (Classic Console Input and `tmux` unsupported; SSH `NOT RUN`; `t=f/t/s`, animation, and Unicode placeholders excluded). Streaming Kitty APC framing bypasses `MAX_STRING_BYTES = 4096` without leaking text; GPU-independent `ImageStore`/`PlacementModel` enforce per-image (`16 MiB` / `4096×4096`) and per-session (`64 MiB` / `128` images / `256` placements LRU) bounds while `harbor-ipc` (introduced in `PROTOCOL_VERSION` 3) syncs blobs incrementally to a `128 MiB` GPU LRU `ImageLayer` ([ADR 0118](./adr/0118-transport-gated-static-kitty-graphics.md)).
- **Relationships:**
  - references Alternate-Screen Buffer Isolation
  - references Terminal
  - references Content Anchor
  - references Local IPC Transport

### Shell Integration Workflows
- **Definition:** Primary-buffer bounded OSC 133 command-anchor tracking (`A`/`B`/`C`/`D`, 256-record cap via `ContentAnchor`), prompt navigation, focus/selection-first command-output highlight & copy, tab-rail/corner exit-status badge (no terminal-row rendering changes, hidden when OSC 133 absent), primary-buffer scrollbar pass/fail command marks (`Finished(Some(0))` / `Finished(Some(code != 0))`) rendered on `harbor-terminal`'s scrollbar via active `Terminal Theme` `Palette` ANSI green/red (`normal[2]`/`normal[1]`) when `scroll_count > 0` (without altering terminal rows or adding `config.toml` toggles in v1) with fail-prioritized click-to-jump, bidirectional failed-command navigation (`shell.previous-failed-command` / `shell.next-failed-command`, default unbound) sharing `focused_command_id`, and validated local `OSC 9;9` / `OSC 7` working-directory inheritance (controlled local reparse points verified on local DOS volumes with distinct canonical spawn path and logical display/naming path; split-pane inheritance follows latest accepted `[shell]` for ordinary tabs, preserves `ExecutablePolicy::Strict` and `profile_id` for Named Session Profiles, and avoids cloning one-shot Project Recipe or `OSC 7577` resume args; split-pane precedence: source/active pane CWD [incl. WSL `--cd` & Git Bash `/c/...`] > owning group `default_directory` > source `initial_directory` [only when ungrouped or owning group has no `default_directory`] > `[shell].directory` > `~`; same-group new-tab precedence: active pane CWD > group `default_directory` > `[shell].directory` > `~`, while empty/non-active groups use group `default_directory` > `[shell].directory` > `~` and ungrouped `NewTab` keeps `[shell].directory` > `~`; Git Bash `/c/...` path translation applies symmetrically across splits, same-group new tabs, and hover-merge; `OSC 9;9` allowlists `\\wsl.localhost\<distro>[...]` / `\\wsl$\<distro>[...]` strictly for `wsl.exe --cd`) coordinated across `harbor-ipc` (introduced in `PROTOCOL_VERSION` 4; scrollbar marks and failed-command navigation synchronized in `PROTOCOL_VERSION` 25) ([ADR 0119](./adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0106](./adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0128](./adr/0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0135](./adr/0135-controlled-local-reparse-point-validation-and-path-semantics.md), [ADR 0136](./adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md), [ADR 0146](./adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md)).
- **Relationships:**
  - references Content Anchor
  - references Alternate-Screen Buffer Isolation
  - references Local IPC Transport
  - references Application Keybindings
  - references Terminal Theme

### Agent & Long-Task Status Protocols
- **Definition:** Bounded, untrusted terminal metadata protocols for long-running tasks and parallel AI coding agents: **OSC 9;4** progress (`0` hidden, `1` normal, `2` error, `3` indeterminate, `4` paused; optional `0..=100` percentage) driving `tab_rail` indicators and active-pane Windows taskbar `ITaskbarList3` progress; **OSC 9** (`9;<message>`, excluding `9;4;...` and `9;9;...`) and **OSC 777** (`777;notify;<title>;<body>`, coexisting with `777;harbor;...` project events) terminal notifications subject to bounded payload validation and rate limiting, delivered via `NotificationCard` when the window is foreground and the pane is focused or via `System Tray Host` (`Shell_NotifyIconW` / `NIF_INFO`) otherwise; and strict-allowlist **OSC 7501** program status (`running` | `waiting_input` | `idle` | `error` with optional message) taking precedence over `OSC 133` on `tab_rail` with `idle`/`RIS`/exit fallback and severity rollup (`waiting_input` > `error` > `running` > `idle`), synchronized over `harbor-ipc` (`PROTOCOL_VERSION` 12) ([ADR 0127](./adr/0127-agent-progress-status-notifications-and-attention-navigation.md), [ADR 0128](./adr/0128-osc99-working-directory-and-active-pane-inheritance.md)).
- **Relationships:**
  - references Shell Integration Workflows
  - references Local IPC Transport
  - references System Tray Host
  - references Notification Presentation

### OSC 7577 Program Resume Protocol
- **Definition:** Authenticated escape-sequence protocol (`OSC 7577 ; body ST`, v0.6) letting local Windows TUI programs and agents (e.g., `pi`, Neovim) register resumable `argv` and optional `cwd` verified by plain `SHA-256(body_before_mac + ":" + token)` against a fresh per-PTY CSPRNG `OSC7577_TOKEN` (never logged, serialized in `Debug`/diagnostics, or sent over IPC). Enforces `±60s` clock windows, monotonic per-`pid` timestamps, strict Ignore-vs-Reject semantics, immunity to unauthenticated resets (`RIS`/`DECSTR`/alt-screen/erase/`OSC 133`), Job-Object PID tracking with start-time verification and ~2s exit grace window, explicit `[resume]` trust policy (`confirm` default, `allowlist`, `deny`, `allow_elevated = false`, `suspected_credentials` guard), crash-safe current-user-DACL `resume-records.json` persistence isolated alongside `tab-groups.json`, interactive `pwsh` 7.3+ verbatim-`argv` execution (refusing `.cmd`/`.bat` shims and non-local SSH/WSL sessions in v1), and Unicode-escaped confirmation review over `harbor-ipc` (`PROTOCOL_VERSION` 15) ([ADR 0133](./adr/0133-osc7577-program-resume-protocol-and-trust-policy.md)).
- **Relationships:**
  - references Local IPC Transport
  - references In-Window Confirmation Overlay
  - references Session Profile Save
  - references TOML User Settings
  - references Portable Distribution Mode
