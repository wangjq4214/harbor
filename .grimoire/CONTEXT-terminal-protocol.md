# Terminal Protocol Domain

Non-obvious Harbor terminal protocol policies and boundaries. Standard VT/CSI/ESC/OSC definitions and parser limits live in `docs/terminal/vt.md`, `docs/terminal/security.md`, and `crates/harbor-parser`.

### XTGETTCAP
- **Definition:** VT terminfo capability query (`DCS + q Pt ST`, semicolon-separated hex capability names).
- **Constraints:** Replies `DCS 1 + r Pt ST` for compile-time registry entries (`TN`=`xterm-256color`, `RGB`=`8/8/8`, `Co`/`colors`=`256`, `U8`=`1`, legacy `u8` name-only UTF-8 boolean, `Su` styled-underline boolean) or `DCS 0 + r ST` when none match.

### Terminfo Capability Declaration
- **Definition:** Harbor's private compile-time `XTGETTCAP` case-sensitive name/value registry (not a host terminfo database).
- **Constraints:** Legacy lowercase `u8` (name-only boolean) is distinct from ncurses numeric `U8` (Unicode vs. ACS line drawing in UTF-8 locales); see [ncurses user_caps(5)](https://invisible-island.net/ncurses/man/user_caps.5.html).

### Alternate-Screen Buffer Isolation
- **Definition:** Buffer-local ownership isolating primary and alternate screen storage, cursor, pen, modes, hyperlinks, and anchors without whole-`Screen` swaps ([ADR 0102](./adr/0102-buffer-local-alternate-screen-ownership.md)).
- **Constraints:** Pointer selections consume the authoritative transition while retaining independent ownership; `CSI 3 J` remains buffer-local and cannot erase saved primary history from the alternate screen.

### OSC 8 Hyperlink
- **Definition:** Hyperlink cell attribute opened by `OSC 8 ; params ; URI ST` and closed by an empty URI, resolved via a compact cell ID into a bounded, reachability-cleaned screen registry ([ADR 0034](./adr/0034-direct-click-host-activation-for-osc8-hyperlinks.md)).
- **Constraints:** Over-limit opens are rejected, not truncated; primary-button clicks request host activation without Ctrl only for `http`/`https`/`mailto`/`file`; parsing and rendering never fetch targets.

### Implicit Terminal Link
- **Definition:** Visible-viewport-detected bare `http://`/`https://` URL (including visible soft-wrapped rows) without OSC 8 markup ([ADR 0126](./adr/0126-implicit-ctrl-click-links-and-local-file-uri-policy.md)).
- **Constraints:** Displays hover underline and pointer cursor only on Ctrl+hover and activates on Ctrl+Click; explicit `OSC 8 Hyperlink` takes precedence; host authorization enforces the scheme allowlist and rejects remote `file:` URIs and UNC paths before opening.

### OSC Default Color Policy
- **Definition:** OSC 10/11/12 set/query default foreground/background/cursor RGB while preserving Harbor alpha and mirroring BEL/ST, and OSC 110/111/112 reset RGBA ([ADR 0059](./adr/0059-atomic-manual-reload-and-terminal-only-fonts.md)).
- **Constraints:** Successful config reload advances the reset baseline while preserving explicit OSC RGB overrides, alpha tracks accepted config, and failed reloads change neither.

### OSC Indexed Palette Policy
- **Definition:** Session-owned 256-entry (0-255) OSC 4 set/query and OSC 104 reset palette shared across primary and alternate buffers ([ADR 0053](./adr/0053-bounded-session-osc-palette-policy.md), [ADR 0059](./adr/0059-atomic-manual-reload-and-terminal-only-fonts.md)).
- **Constraints:** Preserved across alt-screen transitions, `RIS`, `DECSTR`, and SGR reset; whole malformed requests produce no mutation or reply; reload uses the same latest-accepted baseline and explicit RGB override policy as OSC Default Color Policy.

### VT Mouse Reporting
- **Definition:** Independent mouse tracking (`?1003 > ?1002 > ?1000`) and encoding (`?1016 > ?1006 > ?1015 > ?1005 > legacy`) flags ([ADR 0055](./adr/0055-multi-encoding-mouse-reporting.md)).
- **Constraints:** Encoding alone enables no tracking and `RIS` clears flags; legacy `CSI M` preserves effective tracking (not press-only `?9`) and suppresses 1-based coordinates >223; `?1016` reports content-relative physical pixels; horizontal wheel uses SGR 66/67; tracked input outranks local selection/scrollback even without emitted bytes.

### OSC 52 Host-Authorized Clipboard Write
- **Definition:** Host-mediated clipboard write path where terminal parsing emits typed requests without clipboard I/O ([ADR 0048](./adr/0048-bounded-osc52-specific-clipboard-capacity.md), [ADR 0049](./adr/0049-osc52-confirmation-window-and-foreground-policy.md), [ADR 0111](./adr/0111-in-window-liquid-glass-confirmation-overlay.md)).
- **Constraints:** Host revalidates originating live session identity and strict main-window foreground eligibility; supports `c`/empty selection, standard base64, and UTF-8 without NUL up to 4 MiB decoded; reads remain denied; `allow` mode coalesces to latest pending write per session while `confirm` uses the in-window `PopupSlot` overlay admitting one request and rejecting extras.

### Modern SGR Decoration Policy
- **Definition:** Independent underline style (`4:0`-`4:5`, `21` double underline keeping bold) and color (`58`/`59`), overline (`53`/`55`), and foreground-only conceal (`8`/`28`) ([ADR 0051](./adr/0051-modern-sgr-decoration-and-blank-retention-policy.md), [ADR 0052](./adr/0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md)).
- **Constraints:** Painted on space cells as well as glyphs; OSC 8 fallback applies single underline to all non-concealed cells carrying a HyperlinkId (including spaces); conceal is presentation-only, never redaction or disposable capacity; verified `Su` is advertised via `XTGETTCAP` without changing `TERM`.

### Kitty Keyboard Protocol
- **Definition:** Transport-gated progressive keyboard enhancement (`CSI > / < / = / ? u`) targeting all 5 Kitty flags (`1 | 2 | 4 | 8 | 16`) behind [Application Keybindings](./CONTEXT.md#application-keybindings) and [Confirmation Input Gate](./CONTEXT.md#confirmation-input-gate) ([ADR 0117](./adr/0117-transport-gated-kitty-keyboard-protocol.md)).
- **Constraints:** Advertises only implemented bits and accepts only Native Windows VT Input (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and direct WSL (Classic Console Input and `tmux` unsupported; SSH `NOT RUN`); primary and alternate buffers own separate bounded mode stacks cleared on `RIS`/session exit.

### Kitty Graphics Protocol
- **Definition:** Transport-gated static direct-transfer (`t=d`, `m=0/1`, `f=24/32/100`, `o=z`, `a=q/t/T/p/d`) Kitty APC graphics synced incrementally to a `128 MiB` GPU LRU `ImageLayer` ([ADR 0118](./adr/0118-transport-gated-static-kitty-graphics.md)).
- **Constraints:** Strictly scoped to Native Windows VT Input and direct WSL (`t=f/t/s`, animation, and Unicode placeholders excluded); streaming APC framing bypasses `MAX_STRING_BYTES = 4096` without leaking text; `ImageStore`/`PlacementModel` enforce per-image (`16 MiB` / `4096x4096`) and per-session (`64 MiB` / `128` images / `256` placements LRU) bounds.

### Shell Integration Workflows
- **Definition:** Primary-buffer `OSC 133` command-anchor tracking (`A`/`B`/`C`/`D`, 256-record cap via `ContentAnchor`), prompt navigation, command-output highlight/copy, corner exit badge, scrollbar pass/fail marks with click-to-jump and bidirectional failed-command navigation (`focused_command_id`), terminal-layer scrollback sticky prompt header (up to 2 rows, clickable jump-to-prompt sharing `focused_command_id`, synced in `harbor-ipc` `PROTOCOL_VERSION` 26), validated local `OSC 9;9` / `OSC 7` working-directory inheritance, and default-on non-profile-mutating automatic shell integration injection for interactive `pwsh.exe`/`powershell.exe`, `cmd.exe` (`OSC 9;9` only), WSL (`bash`/`zsh`/`fish`), and Git Bash (`bash.exe`) ([ADR 0106](./adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0119](./adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0128](./adr/0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0135](./adr/0135-controlled-local-reparse-point-validation-and-path-semantics.md), [ADR 0136](./adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md), [ADR 0146](./adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md), [ADR 0147](./adr/0147-osc133-sticky-prompt-header.md), [ADR 0153](./adr/0153-automatic-shell-integration-injection.md)).
- **Constraints:** Scrollbar marks use `Terminal Theme` `Palette` `normal[2]`/`normal[1]` only when `scroll_count > 0 && !is_alt` without altering cell rows; sticky prompt header renders inside `harbor-terminal` (`TerminalRenderPipeline`) only when `view_offset > 0 && !is_alt` inside a tracked command's output (pinning up to 2 rows preserving ANSI/font/Nerd Font/emoji styling under active `Terminal Theme` without altering PTY grid geometry or adding `config.toml` toggles in v1); automatic injection is controlled by `[shell].integration` (default `true`) and optional `[profiles.<id>].integration` overrides (synced in `harbor-ipc` v33), materializes embedded scripts atomically into a current-user-DACL portable/instance-isolated `shell-integration/` directory without editing user profile files, applies safe-skip rules (non-interactive/custom flags, Project Recipes, `OSC 7577` resumes, nested `HARBOR_SHELL_INTEGRATION`), preserves custom `PROMPT`/`WSLENV`/`ZDOTDIR`/`XDG_DATA_DIRS`/hooks, and keeps `LaunchProvenance` free of internal bootstrap args; `OSC 9;9` allowlists `\\wsl.localhost\<distro>[...]` / `\\wsl$\<distro>[...]` strictly for `wsl.exe --cd`; Git Bash `/c/...` translation applies symmetrically across splits, same-group new tabs, and hover-merge; split-pane inheritance follows latest `[shell]` or preserves `ExecutablePolicy::Strict` for profiles without cloning one-shot Project Recipe or `OSC 7577` args.

### Agent & Long-Task Status Protocols
- **Definition:** Bounded, untrusted terminal metadata protocols for long-running tasks and parallel AI agents: **OSC 9;4** progress (`0`-`4` states, optional `0..=100`%), **OSC 9** / **OSC 777** notifications (`9;<msg>` excluding `9;4;`/`9;9;`; `777;notify;<title>;<body>`), and strict-allowlist **OSC 7501** program status (`running`/`waiting_input`/`idle`/`error`) ([ADR 0127](./adr/0127-agent-progress-status-notifications-and-attention-navigation.md), [ADR 0128](./adr/0128-osc99-working-directory-and-active-pane-inheritance.md)).
- **Constraints:** Subject to bounded payload validation and rate limiting; `OSC 7501` outranks `OSC 133` on `tab_rail` with `idle`/`RIS`/exit fallback and severity rollup (`waiting_input > error > running > idle`); notifications route via `NotificationCard` when foreground+focused or Windows tray otherwise.

### OSC 7577 Program Resume Protocol
- **Definition:** Authenticated escape-sequence protocol (`OSC 7577 ; body ST`, v0.6) letting local Windows TUI programs/agents register resumable `argv` and optional `cwd` verified by plain `SHA-256(body_before_mac + ":" + token)` against a fresh per-PTY CSPRNG `OSC7577_TOKEN` ([ADR 0133](./adr/0133-osc7577-program-resume-protocol-and-trust-policy.md)).
- **Constraints:** Token is never logged, serialized in `Debug`/diagnostics, or sent over IPC; enforces `+-60s` clock windows, monotonic per-`pid` timestamps, Ignore-vs-Reject semantics, reset immunity (`RIS`/`DECSTR`/alt-screen/erase/`OSC 133`), Job-Object PID/start-time tracking (~2s exit grace), `[resume]` trust policy (`confirm`/`allowlist`/`deny`, `allow_elevated=false`, `suspected_credentials` guard), isolated current-user-DACL `resume-records.json`, and interactive `pwsh` 7.3+ verbatim-`argv` execution (refusing `.cmd`/`.bat` shims and non-local SSH/WSL in v1).
