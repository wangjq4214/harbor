# Transport-Gated Static Kitty Graphics

**Spec ID:** 0058
**Status:** Draft
**Date:** 2026-12-14
**Sources:** GitHub Issues #163 and #177 (parent #151), Issue #171 transport verification (`docs/verification/0171-conpty-codepage-extension-probes.md`, local verification record), [ADR 0118](../adr/0118-transport-gated-static-kitty-graphics.md), [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0075](../adr/0075-calibrated-history-and-text-unit-limits.md), [ADR 0094](../adr/0094-mutation-revisions-and-incremental-terminal-updates.md), [ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), and conversation refinement decisions.

## Requirements

1. **Streaming APC framing and non-leaking protocol decoding**
   - Add a dedicated streaming/chunked APC path in `harbor-parser` for Kitty graphics frames (`ESC _ G ... ST`), bypassing `MAX_STRING_BYTES = 4096` without lifting the `4096`-byte cap on other string families (`DCS`, `PM`, `SOS`, or non-graphics `APC`).
   - Support incremental parser/decoder states across fragmented VT reads and chunked transfers (`m=1` continuing, `m=0` or omitted final), handling `CAN` (`0x18`), `SUB` (`0x1A`), malformed `key=value` headers, invalid base64, corrupt compressed/PNG streams, and oversized frames cleanly by consuming/discarding until `ST` without ever leaking protocol bytes into terminal text.
   - Support direct transfer (`t=d`), formats `f=32` (RGBA), `f=24` (RGB), and `f=100` (PNG), optional `o=z` (zlib decompression), actions `a=q` (query), `a=t` (transmit), `a=T` (transmit and display), `a=p` (place/display), `a=d` (delete with supported selectors), and quiet-response modes (`q=0`, `q=1`, `q=2`).
   - Explicitly reject file, temp-file, and shared-memory transfers (`t=f`, `t=t`, `t=s`) without enabling implicit host file access, returning a standard Kitty error reply when quiet mode permits and consuming any trailing payload safely.

2. **Resource ownership, hard budgets, LRU eviction, and failure behavior**
   - Every graphics resource has a single owner, hard ceiling, reclamation trigger, and observable failure mode:

   | Resource | Owner | Hard Limit | Reclamation Trigger | Observable Failure / Eviction Behavior |
   | --- | --- | --- | --- | --- |
   | In-flight chunked APC staging | `harbor-terminal` graphics decoder (per session) | `16 MiB` encoded payload | Frame completion (`m=0`), `CAN`/`SUB`, `RIS`, session exit | Abort staging immediately, scan remaining APC to `ST` without text leak, emit Kitty error (`EINVAL`/`EFBIG`, honoring `q`) |
   | Single decoded image | `ImageStore` (per session) | `<= 4096×4096` px and `<= 16 MiB` decoded RGBA | `a=d`, LRU eviction, `RIS`, session close | Reject before store insertion; keep existing images untouched; emit Kitty error (honoring `q`) |
   | Per-session decoded image pool | `ImageStore` (per session) | `64 MiB` aggregate RGBA bytes and `128` images | `a=d`, `RIS`, session close | Evict least-recently-used image(s) and cascade-delete dependent placements until within budget |
   | Active placements | `PlacementModel` (per buffer / session) | `256` active placements per session | Image eviction, `a=d`, `RIS`, alt-screen exit, history eviction, pane/session close | Evict/drop oldest placement(s) or reject invalid references (`ENOENT` on `a=p`) |
   | Decode queue / work | `harbor-terminal` session engine | Bounded staging buffer (`16 MiB` active) | Synchronous/bounded step completion or session teardown | Never accumulate unbounded deferred decode queues; cancel on session close |
   | Frontend GPU textures | `ImageLayer` in `harbor-terminal::render` (`renderer` feature) | `128 MiB` VRAM LRU budget (active/visible panes only) | Store eviction, pane close, hidden-pane LRU pressure, GUI detach | Evict least-recently-drawn GPU texture; reload on demand from `harbor-server` if still referenced |
   | Session / IPC identity | `harbor-server` & `harbor-app` | Exact live `SessionId` + monotonic `image_revision` | Session close or client detach | Stale-session image uploads/evictions or projections are ignored/rejected; never cross panes |

3. **Placement coordinates, z-order, scrolling, buffer isolation, and resize/reflow**
   - **Z-order:** Support two deterministic rendering bands—below terminal text (`z < 0`, above cell backgrounds) and above terminal text (`z >= 0`)—ordered deterministically by `(z, placement_order)` within each band.
   - **Cell geometry & clipping:** Compute placement source/destination rectangles in cell/pixel coordinates with explicit viewport and pane bounds clipping; out-of-viewport placements stay tracked (when anchored) without rendering outside pane bounds.
   - **Primary buffer (`ContentAnchor`):** Bind primary-buffer placements to logical line identity (`ContentAnchor` per [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md)), moving with vertical scrollback and automatically reclaiming placements when their anchor line is evicted from history. On width reflow, preserve the logical anchor without stretching or distorting image aspect ratio and clip horizontal/vertical overflow to the viewport.
   - **Alternate buffer isolation:** Keep alternate-screen placements isolated from the primary buffer ([ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md)). Alternate-screen placements bind to grid coordinates, clip or drop out-of-bounds areas on rectangular resize, and clear immediately on alternate-screen exit without mutating primary images or placements.
   - **Erase, reset, and close cleanup:** Erase-display/line actions that clear anchored lines (or `RIS` / `ESC c`), `a=d` delete selectors, pane close, and session close reclaim affected placements and unreferenced/session-owned images cleanly.

4. **Strict module boundaries and client-server synchronization**
   - Keep `harbor-terminal` buildable and testable under `--no-default-features` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)): the protocol decoder outputs constrained typed actions (`GraphicsAction`), never gaining arbitrary mutable access to `Screen` or `wgpu` state.
   - Keep `TerminalProjection` lightweight by carrying placement descriptors (`image_id`, `image_revision`, cell/pixel geometry, z-band, clip) without embedding bulk RGBA blobs inside every incremental cell snapshot ([ADR 0094](../adr/0094-mutation-revisions-and-incremental-terminal-updates.md)).
   - Bump `harbor-ipc` `PROTOCOL_VERSION` from `2` to `3` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)) to sync image blobs incrementally on demand, broadcast evictions, and resync surviving live images when a frontend attaches or reattaches, keeping every IPC message safely below `MAX_FRAME_BYTES` (`64 MiB`).

5. **Transport-gated verification, workload validation, and documentation**
   - Accepted transport scope is strictly **Native Windows VT Input (`ENABLE_VIRTUAL_TERMINAL_INPUT`)** and **direct WSL**.
   - Acceptance requires multi-chunk (`> 4096 B`) Windows/WSL runtime traces and an end-to-end interactive preview workload (such as `yazi`) transmitting, displaying, scrolling/clipping, and deleting static images in the intended pane, plus resource reclamation on resize/reset/close.
   - Do not advertise Kitty graphics capability in protocol/compatibility documentation (`docs/terminal/vt.md`, `docs/terminal/compatibility.md`, `docs/developer/roadmap.md`) until runtime acceptance passes; retain unsupported/deferred exclusions explicitly.

## Solution

Split Kitty graphics into five unidirectionally coupled layers: (1) streaming Kitty `G` APC framing in `harbor-parser`, (2) incremental base64/header/format decoding into constrained `GraphicsAction`s in `harbor-terminal` core, (3) session-owned `ImageStore` and buffer-local `PlacementModel` anchored to primary `ContentAnchor`s or alternate grid coordinates, (4) `harbor-ipc` `PROTOCOL_VERSION` `3` incremental blob + eviction synchronization between `harbor-server` and `harbor-app`, and (5) `ImageLayer` inside `TerminalRenderPipeline` (`renderer` feature) drawing below-text and above-text texture quads within a `128 MiB` GPU LRU cache.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Streaming APC parser | `harbor-parser::Parser` → `VtHandler` | `ESC _ G ... ST` byte stream across arbitrary read chunks | Streaming Kitty APC start/chunk/end callbacks with `> 4096 B` support and zero text leakage on `CAN`/`SUB` or overflow |
| Protocol decoder | `harbor-terminal::parser` → `graphics::Decoder` | Raw Kitty APC control/payload chunks | Validated `GraphicsAction` (`Query`, `Transmit`, `Place`, `Delete`, `ErrorReply`) bounded to `16 MiB` / `4096×4096`; rejects `t=f/t/s` |
| Resource & placement core | `Screen` + `graphics::Decoder` → `ImageStore` & `PlacementModel` | Constrained `GraphicsAction`, `ContentAnchor` lifecycle, `RIS`/alt-screen/eviction events | Bounded RGBA store (`64 MiB` / `128` images LRU), buffer-local placements (`256` cap), and lightweight placement descriptors |
| Client-server IPC sync | `harbor-server` → `harbor-ipc` (`PROTOCOL_VERSION` 3) → `harbor-app` | `TerminalProjection` placement descriptors, image cache misses/evictions, live `SessionId` | Incremental image blob delivery, eviction notices, stale-session filtering, and detach/reattach resync within `64 MiB` frame cap |
| GPU image layer | `TerminalRenderPipeline` → `render::ImageLayer` (`wgpu`) | Placement descriptors, viewport geometry, synced RGBA blobs | Two-band (`z < 0`, `z >= 0`) clipped texture rendering within `128 MiB` VRAM LRU budget |

## End-to-End Tests

### Multi-chunk transmit, display, scroll/clip, and delete on Native VT & direct WSL
- **Given:** A live session over **Native Windows VT Input** or **direct WSL** (including `yazi` image preview or an equivalent multi-chunk fixture `> 4096 B`).
- **When:** The application issues `a=q`, chunked `a=T` (`m=1` ... `m=0`, `f=100` PNG and `f=24`/`f=32` with `o=z`), scrolls the terminal, clips near pane edges, and sends `a=d`.
- **Then:** The application receives expected `OK` replies, the image renders cleanly in the intended pane at expected cells, scrolls/clips without overlapping adjacent panes, and disappears immediately on `a=d`.

### Over-limit, unsupported transfer, and malformed APC safety
- **Given:** A session receiving `t=f` (file path), `t=s` (shared memory), an encoded/decoded image exceeding `16 MiB` or `4096×4096`, corrupt PNG/zlib data, or an APC interrupted by `CAN`/`SUB`.
- **When:** `harbor-parser` and the graphics decoder process the stream.
- **Then:** No host file is opened, no protocol bytes leak into terminal text, existing valid images remain intact, and standard Kitty error replies honor `q=0/1/2`.

### Session budget LRU eviction, alternate-screen cleanup, and resize/reflow
- **Given:** A session storing images up to the `64 MiB` / `128`-image ceiling, plus placements in primary and alternate screen buffers.
- **When:** Additional images exceed the session budget, the primary buffer reflows across width changes or evicts old scrollback lines, or the app enters/exits the alternate screen or triggers `RIS`.
- **Then:** Oldest LRU images and their dependent placements are reclaimed without OOM; primary placements follow `ContentAnchor` without stretching and drop when evicted; exiting the alternate screen clears alt-screen placements while leaving primary intact; `RIS` and session close reclaim all graphics resources.

### Client-server detach/reattach and GPU residency isolation
- **Given:** A `harbor-server` session displaying active static images in `harbor.exe`.
- **When:** `harbor.exe` closes/detaches (releasing `wgpu` resources), later reattaches, or receives stale-session updates after a pane closes.
- **Then:** `harbor-server` retains surviving images/placements, reattaches re-sync active blobs into a fresh `128 MiB` GPU LRU `ImageLayer`, and stale-session updates are rejected.

## Decisions

- **Choice:** Support direct transfer (`t=d`), chunking (`m=0/1`), `f=32`/`f=24`/`f=100`, and `o=z` (zlib) in the first delivery; reject `t=f`/`t=t`/`t=s` without implicit file access.
  - **Reason/source:** Confirmed in refinement; supports real preview clients (`yazi`) while upholding #163/#177 security boundaries against host file/shm exposure.
- **Choice:** Enforce hard limits (`16 MiB` single encoded/decoded, `4096×4096` max dimensions; `64 MiB` / `128` images / `256` placements per session with **LRU eviction**; `128 MiB` frontend GPU LRU).
  - **Reason/source:** Confirmed in refinement to bound memory/VRAM safely beneath `harbor-ipc`'s `64 MiB` `MAX_FRAME_BYTES` while keeping continuous preview navigation responsive.
- **Choice:** Model two z-order bands (`z < 0` below text, `z >= 0` above text), primary `ContentAnchor` binding ([ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md)), and buffer-local alternate-screen isolation ([ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md)).
  - **Reason/source:** Confirmed in refinement; integrates cleanly with Harbor's `background`/`text` render pipeline and anchor-based scrollback eviction.
- **Choice:** Bump `harbor-ipc` `PROTOCOL_VERSION` from `2` to `3` with lightweight projection descriptors and incremental blob sync/reattach recovery.
  - **Reason/source:** Confirmed in refinement per [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md) and [ADR 0094](../adr/0094-mutation-revisions-and-incremental-terminal-updates.md).
- **Choice:** Gate #163 strictly on **Native Windows VT Input** and **direct WSL**; keep Classic Console Input and `tmux` unsupported and SSH `NOT RUN`.
  - **Reason/source:** Confirmed from `docs/verification/0171-conpty-codepage-extension-probes.md` (`NO-GO ON CURRENT PARSER LIMITS / LIMITED-TRANSPORT FEASIBILITY`) and [ADR 0118](../adr/0118-transport-gated-static-kitty-graphics.md).

## Test Plan

- **Model & property tests (`--no-default-features` headless):**
  - Parser fragmentation across arbitrary read chunk boundaries, `> 4096 B` Kitty APC payloads vs. `4096 B` cap preserved for non-graphics strings, `CAN`/`SUB` cancellation, and zero text leakage fuzz/property invariants.
  - Decoder & store invariants: `f=24/32/100` + `o=z`, single-image limit rejections, `t=f/t/s` rejection, `64 MiB` / `128`-image / `256`-placement LRU eviction and cascade placement cleanup, and `ContentAnchor` scroll/reflow/eviction, alt-screen isolation, `a=d`, `RIS`, and close reclamation.
  - IPC & stale identity tests: `PROTOCOL_VERSION` 3 codec roundtrip, incremental blob upload/eviction, detach/reattach resync, and stale `SessionId` rejection.
- **GPU renderer tests (`renderer` feature):** Two-band z-order (`z < 0` vs `z >= 0`), viewport/pane clipping, and `128 MiB` VRAM LRU eviction under active/hidden panes.
- **Windows runtime & real-workload traces:** Multi-chunk (`> 4096 B`) ConPTY probe traces on Native Windows VT Input and direct WSL plus an interactive `yazi` preview trace recorded under `docs/verification/` with revision, OS/ConPTY/app versions, expected vs. observed results, and honest `PASS / FAIL / NOT RUN / BLOCKED` reporting.
- **Workspace quality gates:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`
  - `pwsh -NoLogo -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace`
  - `python scripts/docs/check_docs.py`
  - `python scripts/ci/check_layout.py`

## Out of Scope

- **Windows Classic Console Input (`!ENABLE_VIRTUAL_TERMINAL_INPUT`)** and **clean/unconfigured `tmux`** (proven unsupported in `#171`).
- **SSH and SSH + `tmux`** (remain `NOT RUN` until an authorized SSH endpoint is provisioned and verified).
- **Non-direct transfers & advanced Kitty features:** `t=f`/`t=t`/`t=s`, implicit host file access, animation frames, complex placements/relative placements, Unicode placeholders, Sixel, and capability claims prior to runtime verification.

## Future Evolution

- Revisit SSH transport claims when an authorized SSH test endpoint passes bidirectional multi-chunk APC runtime traces.
- Evaluate file/shm transfer (`t=f`/`t=s`), animation, or Unicode placeholders in separate post-N12 epics only after static direct-transfer graphics is evidenced and accepted.
