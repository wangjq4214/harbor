# VT reference: implemented behavior and deliberate limits

English | [Chinese (zh-CN)](../zh-CN/terminal/vt.md)

[Terminal core](README.md) · [Concepts](concepts.md) · [Embedding](embedding.md) · **VT reference** · [Compatibility](compatibility.md) · [Security](security.md)

This reference describes common supported escape sequences, replies and limits. Application behavior also depends on the host, renderer and transport; see [compatibility](compatibility.md).

## Notation and framing

- `ESC` = byte `0x1b`; `CSI` = `ESC [`; `OSC` = `ESC ]`; `DCS` = `ESC P`; `ST` = `ESC \`.
- Examples below use 7-bit introducers and UTF-8 text. The parser has opt-in 8-bit C1 handling, but `Terminal` does **not** enable it by default. UTF-8 text is not permission to reinterpret continuation bytes as C1 controls.
- `Ps` is a numeric parameter; `Pn` is usually a count. Missing, explicit zero and colon subparameters are sequence-specific, not interchangeable across all commands.
- OSC accepts BEL or ST termination. DCS/APC/PM/SOS use string framing; CAN/SUB cancel unfinished work. Incremental input may split anywhere, including within UTF-8, ESC or ST.
- Bounded consumption of an unknown string family is **safe discard**, not implementation of the feature carried inside it. See [resource limits](security.md#resource-limits-and-what-they-do-not-bound).

## Text, cursor and editing

The following control and editing families are supported:

| Family | Common wire forms | Contract / detail |
| --- | --- | --- |
| Basic controls | BS, HT, LF/VT/FF, CR, SO/SI | Backspace, tab, line feed, carriage return, charset invocation. BEL/ENQ are consumed without a bell/answerback host effect. |
| Cursor movement | `CSI Pn A/B/C/D`, `E/F`, `G`, `H/f`, `d`; aliases `a/e` and HPA | Rows/columns are 1-based on the wire; active margins/origin constrain movement. |
| Save/restore | `ESC 7/8`, `CSI s/u`, `?1048 h/l` | `CSI s` instead sets left/right margins when margin mode is enabled. |
| Erase | `CSI Ps J/K`, `CSI Pn X`, selective `CSI ? Ps J/K` | Erase uses current blank/protection policy; display erase mode 3 handles scrollback. |
| Character edits | `CSI Pn @/P/b` | Insert, delete, repeat. Wide text units require whole-unit invariants. |
| Lines/scroll | `CSI Pn L/M/S/T`, `ESC D/E/M` | Insert/delete lines, scroll regions, IND/NEL/RI. |
| Margins/tabs | `CSI top;bottom r`, `CSI left;right s`, `ESC H`, `CSI Ps g`, `CSI Pn I/Z` | Scroll region, left/right margins, set/clear tab stops and forward/back tab. |
| Charset/alignment | `ESC (/)/*/+` designation, `ESC N/O`, `ESC # 8` | Supported designations include DEC graphics; not every ISO-2022 charset. DECALN fills the visible grid with `E`. |
| Rectangles/protection | `CSI ... $ z/{/x/v/r/t`, `CSI Ps " q` | DECERA/DECSERA/DECFRA/DECCRA/DECCARA/DECRARA; DECSCA selective-erase protection. |
| Reset | `ESC c`, `CSI ! p` | RIS and DECSTR differ. Do not assume a soft reset clears session metadata, palette or nested synchronized-output state. |

## Rendition and modes

SGR supports basic/bright/256/RGB colors, intensity, italic, inverse, conceal, strike, overline and modern underline style/color. Typical forms include `31`, `38;5;n`, `38;2;r;g;b`, `4:0..5`, `58:2::r:g:b`, `24`, `59` and `0` followed by `m`. Colon/semicolon color forms have their own validation. Storing an attribute such as blink does not establish a visible text-blink animation contract. Conceal does not remove source text.

| Modes | Implemented purpose |
| --- | --- |
| Standard `4`, `20` (`CSI Ps h/l`) | Insert and line-feed modes. |
| Private `?1`, `?66`; `ESC =/>` | Application cursor/keypad state and traditional input encoding. |
| Private `?6`, `?7`, `?25`, `?69` | Origin, autowrap, cursor visibility, left/right margins. |
| Private `?47`, `?1047`, `?1048`, `?1049` | Alternate-buffer and cursor-save family; see [buffer concepts](concepts.md#primary-and-alternate-buffers). |
| Private `?1000`, `?1002`, `?1003` | Independent button/button-motion/any-motion tracking flags, effective priority `1003 > 1002 > 1000`. |
| Private `?1005`, `?1015`, `?1006`, `?1016` | UTF-8, urxvt, SGR cell and SGR physical-pixel mouse encoding. Effective priority `1016 > 1006 > 1015 > 1005 > legacy`. Encoding alone enables no tracking. |
| Private `?1004` | Edge-triggered focus reports `CSI I/O`; enabling alone or repeated focus observations emit nothing. |
| Private `?2004` | Bracketed paste framing around actual paste input. |
| Private `?2026` | Nested synchronized-output suppression of ordinary presentation, not suppression of parsing. Recovery presentation is host-owned. |
| Private `?9001` | Session-owned ConPTY `win32-input-mode` (`CSI Vk ; Sc ; Uc ; Kd ; Cs ; 1 _`, including key-up events and `ENHANCED_KEY` / lock bits). Preserved across alternate-screen swaps and `DECSTR`; cleared on `RIS`. Applies only when neither Kitty keyboard flags nor `modifyOtherKeys` are active. |
| `CSI Ps SP q` | Cursor shape/blink selection (DECSCUSR). |
| `CSI > 4 ; Ps m`, `CSI > 4 m`, `CSI ? 4 m` | Buffer-local xterm `modifyOtherKeys` (`0` off, `1` special keys, `2` all modified keys excluding plain shifted text; `CSI > 4 m` resets to `0`). `CSI ? 4 m` replies `CSI > 4 ; <n> m`. Cleared on `DECSTR` / `RIS`. |
| `CSI > Ps u`, `CSI < Ps u`, `CSI = Ps;mode u`, `CSI ? u` | Kitty keyboard protocol Flags `1 \| 2 \| 4 \| 8 \| 16` (disambiguate, report event types, report alternate keys, report all keys, report associated text). Buffer-local bounded stack (capacity 64 per primary/alternate buffer; reset on `RIS` / `DECSTR`). Transport-gated: verified on Native Windows VT Input (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and direct WSL only; Classic Console Input, `tmux`, and unverified SSH paths are not supported. |

Keyboard input encoding precedence is `Kitty keyboard > modifyOtherKeys > win32-input-mode (?9001) > legacy`.

Modes are set/reset by `h/l`; unsupported mode queries report unknown. `?9` press-only X10 tracking is not implemented; legacy `CSI M` **encoding** under supported tracking is a different capability. Legacy coordinates above 223 and UTF-8 coordinates above 2015 are suppressed, not wrapped.

## Queries and replies

| Request | Current reply / restriction |
| --- | --- |
| `CSI 5 n` | `CSI 0 n` (status OK). |
| `CSI 6 n`, `CSI ? 6 n` | Standard/private CPR with current 1-based cursor coordinates respecting the implemented origin/margin rules. |
| `CSI c` or `CSI 0 c`, `ESC Z` | Primary DA / DECID: `ESC [ ? 62 ; 6 ; 17 ; 22 ; 28 c`. |
| `CSI > c` or `CSI > 0 c` | Secondary DA: `ESC [ > 1 ; 1 ; 0 c`. Fixed protocol identity, not the application build version. |
| `CSI Ps $ p`, `CSI ? Ps $ p` | DECRQM/DECRPM mode status; only the supported request shape. |
| `DCS $ q Pt ST` | DECRQSS for implemented SGR, scroll/margin, cursor-style and protection status strings; not arbitrary terminal state. |
| `DCS + q hex-names ST` | XTGETTCAP registry: `TN=xterm-256color`, `RGB=8/8/8`, numeric `Co/colors=256`, numeric `U8=1`, and lowercase `u8` and `Su` name-only booleans. Unknown/malformed names are skipped; no match/overflow produces the defined failure frame. |
| `CSI ? u` | Kitty keyboard active flags query for the current buffer: `CSI ? <flags> u` (`flags` in `0..=31`). |
| `CSI ? 4 m` | xterm `modifyOtherKeys` query (`XTQMODKEYS`) for the current buffer: `CSI > 4 ; <level> m` (`level` in `0..=2`). |

Tertiary DA (`CSI = c`) and XTVERSION (`CSI > q` / `CSI > 0 q`) intentionally produce no reply; no Kitty/Ghostty terminal identity or version is claimed despite Kitty keyboard protocol support. Numeric XTGETTCAP values are decimal text before hex encoding (`Co=256` → `436F=323536`, `U8=1` → `5538=31`), not name-only booleans. Uppercase `U8` controls Unicode-versus-ACS line drawing in UTF-8 locales; legacy lowercase `u8` remains distinct and has a known ncurses naming collision. Multiple-name handling differs from xterm's stop-at-first-unknown behavior. This is not a complete terminfo database.

Replies are byte output, **not** `TerminalOutputEvent` values. On the queued live/custom-I/O path the session drains replies from `Screen` and writes them to the input endpoint. Direct `Terminal::put_bytes/process_output` only parse; they do not implement an external reply transport. A lower-level parser/screen integrator can drain `Screen::drain_replies`, but must also handle buffer transitions and every other integration obligation. The current `Terminal` facade offers no public direct reply-drain method. See [I/O reply handling](../../crates/harbor-terminal/src/io.rs).

## OSC and string families

| Family | Implemented semantics / boundary |
| --- | --- |
| OSC `0/1/2` | Validated title change/reset event. No native title mutation inside the core. |
| OSC `4/104` | Session-owned indexed palette set/query/reset. Malformed requests do not partially mutate; valid operations run in order. |
| OSC `10/11/12`, `110/111/112` | Default foreground/background/cursor RGB set/query and explicit reset. Sets preserve configured alpha; query mirrors BEL/ST termination. |
| OSC `7` | Validated working-directory URI metadata, not chdir/filesystem authority. Host validation rejects remote/UNC/traversal/mapped-drive forms, follows controlled local reparse points (OneDrive/junction/symlink) verified via `GetFinalPathNameByHandleW` and handle-identity checking to stay on a local DOS volume, and pins canonical ancestor handles via `harbor_pty::local_directory` (retaining the logical path for user-facing naming/display). Works natively alongside `OSC 9;9` without requiring `scripts/shell/harbor-project.ps1` or modifying user profile files. |
| OSC `9;9` | Windows-standard working-directory reporting (`OSC 9;9;<path>`, `BEL`/`ST` terminated). Accepts unquoted or matching outer-double-quoted Windows drive-letter paths (raw UTF-8, no percent-decoding, preserving semicolons; normalized `\` → `/` with leading `/`), single-leading-slash POSIX absolute paths, and allowlisted WSL UNC paths (`\\wsl.localhost\<distro>\...` / `\\wsl$\<distro>\...` for `wsl.exe --cd` split inheritance only) up to `2048` bytes. Empty `OSC 9;9;` resets CWD; bare `OSC 9;9`, `OSC 9;9;""`, malformed, oversized, control-character, invalid-UTF-8, unmatched/embedded-quote, relative, drive-relative, non-WSL UNC, and Win32 device/extended payloads are consume-ignored and **never** fall back to `OSC 9` notifications. Shares session `working_directory` with `OSC 7` (last valid report wins; `RIS` resets) and reuses `harbor_pty::local_directory` (Win32 paths only; WSL UNC is never treated as a local Win32 directory). |
| OSC `8` | Bounded cell-linked hyperlinks. Parsing/rendering never opens or fetches a URI. |
| OSC `52` | Bounded UTF-8 system-clipboard **write request** subset only; no reads, non-system selections or terminal-owned OS clipboard access. |
| OSC `133` | Prompt/command markers A/B/C/D and optional exit code on primary screen (bounded `256`-command `ContentAnchor` tracker); drives `PreviousPrompt`/`NextPrompt` navigation, clickable pass/fail scrollbar marks (rendered with the active terminal theme ANSI green/red when scrollback exists, prioritizing failures on overlap), bidirectional failed-command navigation (`shell.previous-failed-command` / `shell.next-failed-command`), completed-command execution duration tracking (`OSC 133;C` to `D` with no live timer while running, compact `<1ms`/`ms`/`s`/`m s`/`h m` formatting, zero v1 config keys) shown as non-mutating right-aligned terminal-layer pills on visible prompt rows and the sticky prompt header (respecting the active terminal theme, scrollbar clearance, and automatic non-overlap hiding without changing PTY geometry or copied text) plus Tab Rail tooltips, a scrollback-only clickable sticky prompt header (terminal-layer overlay pinning up to 2 primary-buffer rows with ANSI/font styling when scrolled inside a tracked command's output, sharing `focused_command_id`, hidden on alternate screen, `view_offset == 0`, short viewports, or non-OSC-133 shells), unwrapped `CopyCommandOutput` extraction, and status metadata without executing commands or leaking across alternate screen. Harbor automatically injects built-in `OSC 9;9` / `OSC 7` / `OSC 133` emission for interactive `pwsh.exe`/`powershell.exe`, `cmd.exe` (`OSC 9;9` only), WSL (`bash`/`zsh`/`fish`), and Git Bash without editing user profile files; disable with `[shell].integration = false` (or override per profile via `[profiles.<id>].integration`). |
| OSC `9;4` | Progress indicator states `0` (hidden), `1` (normal), `2` (error), `3` (indeterminate), and `4` (paused) with optional `0..=100` integer percentage. Malformed `9;4;...` payloads are consume-ignored and never fall back to `OSC 9` notifications. Drives compact `tab_rail` indicators and Windows taskbar `ITaskbarList3` progress for the active pane; `RIS` and session exit reset state to `0`. |
| OSC `9` / OSC `777;notify` | Bounded control-free UTF-8 terminal notifications (`OSC 9;<message>` excluding `9;4;...` and `9;9;...`, up to `1024` bytes; `OSC 777;notify;<title>;<body>`, title up to `256` bytes, body up to `1024` bytes preserving semicolons). Invalid, oversized, or control-character payloads are consume-ignored. Server enforces sliding-window per-session (`3 / 5s`) and global (`10 / 5s`) rate limiting. Foreground + focused pane displays only an in-window non-focus-stealing `NotificationCard`; backgrounded/detached or unfocused panes emit a `Shell_NotifyIconW` (`NIF_INFO`) tray balloon whose click wakes/focuses the originating pane. |
| OSC `777;harbor;1` | Bounded opt-in environment/current-directory/agent metadata; see the [wire protocol](../../scripts/shell/README.md#protocol-and-verification-boundary). Coexists with `OSC 777;notify;...`. Parsing is inert; only an explicit application split/save/launch action can use it. A declared WSL/SSH target is not verified remote identity. |
| OSC `7501` | Strict-allowlist program status `OSC 7501;<state>[;<message>]` accepting only `running`, `waiting_input`, `idle`, or `error` with an optional control-free UTF-8 message (up to `256` bytes). Unknown states and malformed payloads are consume-ignored. Overrides `OSC 133` badges in `tab_rail` and falls back to `OSC 133` on `idle`, `RIS`, or session exit. Multi-pane tabs and tab groups roll up severity as `waiting_input` > `error` > `running` > `idle`. |
| OSC `7577` | Program Resume Protocol (v0.6, `OSC 7577 ; body ST`, `BEL`/`ST` terminated) for local Windows sessions. Authenticated with a fresh per-PTY CSPRNG `OSC7577_TOKEN` using plain lowercase-hex **`SHA-256(body_before_mac + ":" + token)`** (not RFC 2104 HMAC), with `mac` required as the final key. Enforces a `±60s` clock window, monotonic per-`pid` timestamps, strict key/base64/UTF-8/control-char/Windows-path/`need` checks, and Harbor's `4096`-byte ordinary OSC cap (`>= 64` `argv` elements supported). Failed `mac`/time/rollback/truncation/`?` are **ignored** without mutating existing records; post-MAC/time validation failures are **rejected** and clear all records for that `pid`. Unauthenticated `RIS`, `DECSTR`, alternate-screen transitions, erases, and `OSC 133` never clear resume records; records clear on authenticated `clear=1`, owning process exit (after ~2s grace window), or intentional tab/pane close. |
| `APC G` (`ESC _ G ... ST`) | Transport-gated static Kitty graphics subset: direct transfer (`t=d`), chunking (`m=0/1`), `f=24`/`32`/`100`, `o=z` (zlib), `a=q/t/T/p/d`, `q=0/1/2`, and two z-order bands (`z < 0` below text, `z >= 0` above text). Streaming Kitty APC path bypasses the `4096`-byte cap while enforcing `16 MiB` encoded / `4096x4096` / `16 MiB` decoded RGBA per image, `64 MiB` / `128` images / `256` placements per session (LRU), and `128 MiB` frontend GPU VRAM LRU. Primary placements follow logical line anchors; alternate-screen placements isolate and clear on exit. Rejects `t=f/t/s` without host file access. Verified on Native Windows VT Input (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and direct WSL only. |
| Other DCS/APC/PM/SOS | Framing/discard paths (`MAX_STRING_BYTES = 4096`) do not implement Sixel, arbitrary passthrough, or non-graphics APC commands. |

## Safe examples

These byte recipes use controlled text and can be fed to `Terminal::put_bytes` in the [headless program](README.md#minimal-headless-use). Avoid feeding experiments to a production interactive session; cursor/erase/alternate-buffer commands mutate its display.

```rust
use harbor_terminal::Terminal;

fn main() {
    let mut terminal = Terminal::new_headless(3, 20);
    terminal.put_bytes(b"\x1b[31mred\x1b[0m");
    assert_eq!(terminal.screen().cell(0, 0).raw_text(), "r");

    // CUP row 2, column 3, then ordinary source text.
    terminal.put_bytes(b"\x1b[2;3Hok");
    assert_eq!(terminal.snapshot().cell_char(1, 2), 'o');

    // A styled underline with a separate RGB underline color.
    terminal.put_bytes(b"\x1b[3;1H\x1b[4:3;58:2::255:80:80mcurve\x1b[0m");
    assert_eq!(terminal.snapshot().cell_char(2, 0), 'c');
}
```

Wire-only query example (requires an actual reply-reading transport, not the direct headless feed above):

```text
send:    ESC [ 6 n
receive: ESC [ row ; col R

send:    ESC P + q 544E ESC \        # hex "TN"
receive: ESC P 1 + r 544E=787465726D2D323536636F6C6F72 ESC \
```

## Unsupported features

Kitty graphics non-direct transfers (`t=f`, `t=t`, `t=s`), animation frames, relative/Unicode placeholders, Sixel rendering, iTerm-style OSC 1337 file/image transfer, OSC 52 reads, tmux DCS passthrough wrappers, and broad window-manipulation controls are not supported contracts here. Both Kitty keyboard and static Kitty graphics support are transport-gated to Native Windows VT Input (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and direct WSL; Classic Console Input (`!ENABLE_VIRTUAL_TERMINAL_INPUT`), `tmux`, and unverified SSH paths are excluded. Well-framed payload discard is not a positive capability reply. Complex script shaping and font ligatures remain outside the current text contract. Do not advertise a Kitty/Ghostty identity because Kitty keyboard/graphics or another modern extension works.
