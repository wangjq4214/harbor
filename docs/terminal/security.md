# Security and resource boundaries

English | [Chinese (zh-CN)](../zh-CN/terminal/security.md)

[Terminal core](README.md) · [Concepts](concepts.md) · [Embedding](embedding.md) · [VT reference](vt.md) · [Compatibility](compatibility.md) · **Security**

Treat every output byte as untrusted, including output from local files, build tools, SSH sessions and WSL guests. Parsing safely does not make the producer trusted. The core may validate metadata or request a host effect; only the host can authorize and perform that effect. This is a terminal-processing boundary, not a sandbox for child processes or a guarantee of bounded total process memory/CPU.

## Host authority versus terminal state

| Output or interaction | Core behavior | Host obligation |
| --- | --- | --- |
| Title OSC `0/1/2` | Validated title/reset event | Treat as untrusted display metadata; do not make it an identity/security indicator or execute it. |
| OSC `7` | Validated working-directory URI metadata | Do not chdir, read files, access the network or map a remote hostname to local authority automatically. |
| OSC `8` | Bounded cell-linked URI attribute; pointer interaction can request activation | Require the intended user action and current session/target; validate scheme/path policy at execution. Parsing, hover and rendering must not fetch/open targets. |
| Implicit `http://`/`https://` URLs | Visible-viewport-only detection (including visible soft-wrapped rows); Ctrl+hover underline/pointer cursor and Ctrl+Click activation; explicit OSC 8 takes precedence | Same host URI/path validation and execution boundary as OSC 8; never scan full scrollback history. |
| OSC `52` | Typed, bounded clipboard write candidate | Authorize the originating live session and current foreground context, then use an explicit host clipboard effect. |
| OSC `133` | Prompt/command lifecycle markers and optional exit-code metadata | Do not execute commands, inject input or treat the markers as authenticated shell identity. |
| OSC `7577` | Token-authenticated (`SHA-256(body_before_mac + ":" + token)`) resume candidate; immune to `RIS`/`DECSTR` | Validate `pid` against session Job Object (`IsProcessInJob`) and start time (`GetProcessTimes`), enforce `[resume]` trust policy (`confirm` default, `allowlist`, `deny`, `allow_elevated = false`, `suspected_credentials` guard), persist with owner-only Windows DACL + SID check, escape misleading Unicode before display, refuse `.cmd`/`.bat` shims, execute verbatim in interactive `pwsh` 7.3+ without trusting `OSC 7`/`9;9` for CWD, never retry failed launches, and never log/transmit `OSC7577_TOKEN`. |
| Read-model `ActionTarget` | Neutral navigation/URI/file data | Validate content plus session/query lifetime, then independently authorize any action. |
| Paste/input | Mode-aware input encoding | Obtain clipboard text/image or dropped paths and user consent at the host boundary, apply paste policy, shell-aware escaping, and control-character rejection (`\0`/`\r`/`\n`) before delivery, and refuse remote SSH injection/upload. Bracketed paste is framing, not a shell-execution sandbox. |
| External editor launch | Read-only plain UTF-8 extraction (OSC 133 command output or visible viewport fallback) | Write snapshots into a bounded, current-user-DACL, instance-isolated `editor-snapshots` directory (`16 MiB` per file, `50` files / `128 MiB` FIFO, `24h` TTL), spawn directly with structured arguments (no shell string interpolation), reject `.cmd`/`.bat` batch shims, and omit snapshot text/paths from logs and diagnostics. |

The terminal's safe hyperlink activation path accepts `http`/`https`/`mailto`/`file` schemes; Harbor's Windows host additionally enforces a local-only `file:` policy rejecting remote authorities (e.g. `file://remotehost/...`), UNC paths (`\\server\share`), `file:////server/share`, `file:///\\server\share`, percent-encoded leading backslashes (`%5c`), and control characters before invoking `ShellExecuteW`. That allowlist alone does not make a URI safe, and a displayed label need not equal its target. Use structured OS-opening APIs, not string interpolation into a shell command. Custom hosts may choose a stricter policy or disable activation entirely.

SGR conceal hides presentation, **not** retained text, selection copy or search. Never use it to redact secrets. Snapshots, read pages, URI metadata and host logs can contain sensitive source data even when the visible glyphs are hidden.

## OSC 52: delivery is not authorization

The supported subset accepts selection `c` or empty selection, standard base64 with valid optional padding, and decoded UTF-8 without NUL. Tabs/newlines are preserved. Empty decoded text requests clearing the clipboard under the same authorization as a nonempty write. Reads (`?`), other selections, malformed/incomplete data and over-limit requests do not disclose or modify the clipboard.

`ClipboardDelivery` controls **pending retention**, not permission:

| Delivery | Behavior |
| --- | --- |
| `Latest` (engine default) | Replace the unexecuted candidate with the newest valid write; do not accumulate a write archive. |
| `First` | Keep the first pending candidate until drained; useful for immutable confirmation contents. |
| `Discard` | Reject new candidates and release an already pending write. |

A pure headless consumer should set `Discard` before feeding bytes if clipboard candidates are unnecessary. A live host must set policy before attaching/ingesting output; attachment preserves the configured delivery mode. Discard avoids decoded candidate allocation but does **not** eliminate bounded parser retention of OSC 52 wire bytes.

Harbor's application policy maps allow/deny/confirm to Latest/Discard/First. Its allow setting is **not** permission for every terminal process: admission requires the originating active live session, a non-minimized window and actual main-window foreground ownership. Execution revalidates eligibility and identity. Confirm retains one immutable request; its own foreground confirmation window can continue only that admitted request, not admit arbitrary background requests. Tab/source changes, closure or external focus loss cancel authority. Approval is single-use, not a permanent grant.

A custom embedder does not inherit this application policy merely by linking the engine. Preserve session identity when draining events; do not attach an old candidate to whichever tab is now active. Recheck immediately before the OS effect, release obsolete payloads, and report real clipboard-backend failure without a fabricated success or payload-bearing diagnostic. Closure also requires dropping host-owned candidates: the engine cannot revoke a `ClipboardWrite` already copied out by the host.

## Resource limits and what they do not bound

These are current implementation constants, not user-configurable security settings or a universal memory budget. Consult the linked source before changing integration assumptions.

| Resource | Current bound / behavior | Owner |
| --- | --- | --- |
| CSI/DCS numeric accumulation | 16 parameters, 8 subparameters per parameter, 2 intermediate bytes; numeric cap 65535. Excess/overflow is handled by the parser's ignore/recovery rules, not an invitation to execute an accepted prefix as the whole request. | [Parser parameters](../../crates/harbor-parser/src/params.rs) |
| Ordinary OSC | 4096 retained bytes, excluding the special OSC 52 write allowance below. Overflow suppresses dispatch while framing/cancellation scanning continues. | [Parser strings](../../crates/harbor-parser/src/core.rs) |
| Kitty graphics APC (`ESC _ G ... ST`) | Streaming APC path bypasses the 4096-byte string cap; enforces 4096-byte control header, 16 MiB encoded payload, 4096x4096 max dimensions, and 16 MiB decoded RGBA per image; 64 MiB / 128 images / 256 active placements per session (LRU); 128 MiB frontend GPU VRAM LRU; rejects `t=f`/`t=t`/`t=s` without host file access. | [Graphics decoder](../../crates/harbor-terminal/src/graphics/decoder.rs), [image layer](../../crates/harbor-terminal/src/render/image.rs) |
| Other DCS/APC/PM/SOS payload processing | 4096-byte string cap before overflow/discard behavior; bounded callbacks are not Sixel or arbitrary passthrough support. | [Parser strings](../../crates/harbor-parser/src/core.rs) |
| Kitty keyboard stack | Buffer-local bounded stack (capacity 64 per primary/alternate buffer; reset on `RIS` / `DECSTR`), strictly masked to implemented flags (`1 \| 2 \| 4 \| 8 \| 16`). | [Cursor/mode stack](../../crates/harbor-terminal/src/screen/cursor.rs) |
| OSC `133` command tracker | Bounded 256-record `ContentAnchor` tracker on the primary buffer (oldest-first eviction); isolated from alternate-screen activity. | [Command tracker](../../crates/harbor-terminal/src/command_tracker.rs) |
| OSC `7577` resume record | `4096`-byte ordinary OSC wire cap (exceeding v0.6 minimum `2048` bytes), `1..=128` `argv` elements, `±60s` clock window, per-PTY 43-char base64url `OSC7577_TOKEN` (stripped from inherited env, omitted on `deny` or unapproved elevation, never logged or sent over IPC). Stored in `resume-records.json` with current-user-only Windows DACL and SID check, rejecting reparse points. | [OSC 7577 parser](../../crates/harbor-terminal/src/parser/osc7577.rs), [resume store](../../crates/harbor-server/src/resume_state.rs) |
| OSC 52 wire data | 5,592,408 base64 data bytes only for exact `52;c;` / `52;;` prefixes, plus those prefix bytes; ordinary OSC retains its smaller cap. | [OSC-specific parser limit](../../crates/harbor-parser/src/core.rs) |
| OSC 52 decoded candidate | 4,194,304 UTF-8 bytes, no NUL; complete rejection rather than truncation. One pending candidate per engine delivery policy. | [Decoder](../../crates/harbor-terminal/src/parser/osc52.rs), [ClipboardWrite](../../crates/harbor-terminal/src/types.rs) |
| Title | At most 256 Unicode scalar values, control-free UTF-8; invalid/overlong requests rejected rather than truncated. | [Title parser](../../crates/harbor-terminal/src/parser/osc_title.rs) |
| OSC 7 | Host at most 255 bytes; decoded path at most 2048 bytes, with URI/UTF-8 validation. | [CWD parser](../../crates/harbor-terminal/src/parser/osc7.rs) |
| OSC 9;9 | Unquoted path payload at most 2048 bytes, raw UTF-8 with no percent-decoding; rejects control chars, unmatched/embedded quotes, empty `""`, relative, drive-relative, non-WSL UNC, and Win32 device/extended paths. Allowlists `\\wsl.localhost\<distro>[...]` / `\\wsl$\<distro>[...]` solely for `wsl.exe --cd` split inheritance (never treated as local Win32 paths). Strictly reserved (never falls back to `OSC 9` notifications); `harbor_pty::local_directory` follows controlled local reparse points (OneDrive/junction/symlink) verified via `GetFinalPathNameByHandleW` and handle-identity checking (volume serial + file index against the retained probe handle) so the canonical final path and every ancestor stay on a local non-UNC, non-mapped DOS volume while retaining `logical_path()` for naming/display. State files such as `resume-records.json` still strictly reject reparse points. | [OSC 9/9;9 parser](../../crates/harbor-terminal/src/parser/osc9.rs), [local-dir pin](../../crates/harbor-pty/src/local_directory.rs) |
| OSC 8 | URI at most 2048 bytes, optional ID at most 250 bytes; control-free UTF-8. Registry cleanup is reachability-based every 256 new allocations, not a fixed 256-live-link cap. | [Link parser](../../crates/harbor-terminal/src/parser/osc8.rs), [registry](../../crates/harbor-terminal/src/screen/hyperlink.rs) |
| Terminal reply buffer | 1024 bytes; complete replies accepted/dropped atomically, not truncated wire fragments. | [Screen](../../crates/harbor-terminal/src/screen.rs) |
| XTGETTCAP collector/reply | 256 request payload bytes, 256 framed reply bytes; overflow produces the defined failure response. | [Capability collector](../../crates/harbor-terminal/src/parser/xtgettcap.rs) |
| PTY reader queue | 32 events; reader uses a 4096-byte buffer and backpressures when the queue fills. Queue plus current chunk is not a bound on OS pipes, parsed state or host copies. | [Session I/O](../../crates/harbor-terminal/src/io.rs) |
| Default scrollback | 1000 history physical rows plus visible rows; not a byte budget. | [NormalBuf](../../crates/harbor-terminal/src/normal_buf.rs) |
| Clipboard image temp store | Fixed bounds: `128 MiB` raw RGBA, `32 MiB` encoded PNG, max `50` files and `128 MiB` total (oldest-first FIFO eviction), `24h` TTL cleanup on startup and write (no wipe on clean exit); current-user-only Windows DACL, rejecting reparse points, isolated per installed/portable/instance mode; never logged in diagnostics. | [Clipboard image store](../../src/clipboard_image.rs), [path helper](../../crates/harbor-config/src/paths.rs) |
| Retained text unit | 1024 UTF-8 source bytes including the lead scalar; preserve the scalar-aligned admitted prefix and drop further extensions until the next independent unit, in live primary and alternate screens too. No font-dependent truncation or recoverable dropped source. | [Cell writer](../../crates/harbor-terminal/src/screen/edit/cell_writer.rs), [policy/provenance](../../.grimoire/adr/0075-calibrated-history-and-text-unit-limits.md) |
| Bounded content page | Default 32 rows / 1024 units / 64 KiB payload; maxima 128 rows / 4096 units / 256 KiB. Counts source and copied URI/ID payload, not allocator overhead. Invalid budgets and indivisible oversized units return errors. | [Read model](../../crates/harbor-terminal/src/read_model.rs) |

A fixed parser accumulator bounds **unfinished sequence retention**, not total traffic or total work. Scanning still costs time proportional to incoming bytes, including discarded bytes. A reader drain can process a refilling queue; the queue capacity alone is not a wall-clock bound on one UI turn. Synchronous PTY writes, resize barriers and host effect calls also require scheduling/error policy.

Important remaining limits:

- The number of cells grows with requested grid dimensions, and resize prepares detached state. ConPTY's signed-16-bit cell conversion is not a safe allocation budget; impose practical host maxima before constructing/resizing.
- The per-unit admission cap is not a global byte budget: grid/history dimensions, allocator overhead, simultaneous buffers and copied snapshots still consume memory. Row-limited history alone does not establish a process-memory ceiling. Direct public cell mutation can bypass ingestion invariants; embedders should feed output through the parser.
- Ordinary title/CWD/shell-marker events use a vector. The single-pending-write rule applies to clipboard candidates, not an all-events global cap. Drain or discard other events regularly; bound your own queued copies and delayed work.
- Visible snapshots share unchanged row payloads and copy changed rows (including their suffixes); an initial projection or reconstruction may copy the full visible grid. Retained older snapshots can keep superseded rows alive. Explicit flat materialization copies all requested cells. Repeatedly storing snapshots/pages/search jobs can defeat per-operation bounds. Release obsolete data and limit concurrent sessions, jobs, queues and result archives.
- Unsupported image/file-transfer protocols (such as Sixel, iTerm2 OSC 1337, and Kitty non-direct `t=f`/`t=t`/`t=s`) have no supported decoder or file-access contract. Their discard or rejection behavior is not proof that adding a decoder would be safe.
- GPU resource checks do not replace host device/surface recovery or an application-wide memory limit. Child processes themselves are not sandboxed by parser limits.

A partial, cancelled or stale content scan must not become a complete negative result or an actionable stale target. Check `read_model` and `literal_search` API documentation when building a content consumer.

## Recovery and diagnostics

Malformed/over-limit input should recover at supported framing/cancellation boundaries without executing host effects from rejected requests. Do not truncate a rejected URI or clipboard candidate into a different accepted value. Preserve parser state across valid arbitrary chunk boundaries and resize; do not strip escapes to manufacture a clean stream.

Log content-free reasons, lengths and safe identifiers where needed, not clipboard text, base64, terminal source, sensitive paths or arbitrary control-rich payloads. A rejected query/unsupported protocol should not trigger an invented OS action or disclosure reply. Rate-limit host diagnostics so a noisy producer cannot create an unbounded log/notification stream.
