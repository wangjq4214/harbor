# Transport-Gated Static Kitty Graphics

**Status:** Active
**Date:** 2026-12-14
**Applies to:** `crates/harbor-parser/src/core.rs`, `crates/harbor-terminal/src/graphics/`, `crates/harbor-terminal/src/render/image.rs`
**Enforced by:** `crates/harbor-parser/src/core/kitty_graphics_tests.rs`, `crates/harbor-terminal/src/graphics/store_tests.rs`, `scripts/terminal/verify_kitty_graphics.py`
**Revisit when:** Animation, indirect transfers, or new transports (Classic Console/tmux/SSH) become verified and supported.

## Context

Issue [#163](https://github.com/wangjq4214/harbor/issues/163) (`[N12]`) and contract task [#177](https://github.com/wangjq4214/harbor/issues/177) track gated delivery of static [Kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/) support on Windows. Because Harbor executes terminal sessions over bundled Windows ConPTY (`1.24.260710001`), Issue `#171` ran bidirectional ConPTY APC transport probes (`docs/verification/0171-conpty-codepage-extension-probes.md`, local verification record) before committing to production design:

- **Native Windows VT Input** (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and **direct WSL (`Ubuntu`)** round-tripped bounded APC queries/transmits (`ESC _ G ... ST`) and APC replies (`ESC _ G i=<id>;OK ST`) byte-for-byte up to `4096` bytes.
- **Native Windows Classic Console Input** (`!ENABLE_VIRTUAL_TERMINAL_INPUT`) mangled Harbor's inbound APC reply into an `Alt+\` (`0x5c`) `KEY_EVENT`, making bidirectional Kitty graphics unsupported on that path.
- **Clean `tmux 3.2a`** (`TERM=screen`) consumed `ESC _ ... ST` as a pane title string and dropped replies (`DCS tmux;` passthrough is not implemented).
- **SSH** and **SSH + `tmux`** remained `NOT RUN` due to no provisioned authorized SSH endpoint.
- **Parser string cap bottleneck:** `harbor-parser` (`crates/harbor-parser/src/params.rs`) enforces `MAX_STRING_BYTES = 4096`, which truncates real image payloads (`> 4096` B) while scanning to `ST` without text leakage.

In addition, Harbor's architecture requires graphics state, decoding, and storage to stay GPU-independent in `harbor-terminal` ([ADR 0045](./0045-gpu-independent-terminal-core-boundary.md)), preserve primary logical-anchor reflow vs. alternate-screen rectangular isolation ([ADR 0042](./0042-content-anchors-and-buffer-specific-resize.md), [ADR 0102](./0102-buffer-local-alternate-screen-ownership.md)), and synchronize cleanly across the `harbor-server`/`harbor` named-pipe boundary ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)) without blocking incremental cell updates ([ADR 0094](./0094-mutation-revisions-and-incremental-terminal-updates.md)).

## Decision

1. **Transport-gated support scope:** Accept and verify static Kitty graphics strictly for **Native Windows VT Input (`ENABLE_VIRTUAL_TERMINAL_INPUT`)** and **direct WSL**. Keep Classic Console Input and unconfigured `tmux` explicitly unsupported, keep SSH paths `NOT RUN` until verified on an authorized endpoint, and withhold protocol capability claims until runtime acceptance (including a real preview workload such as `yazi`) passes.
2. **Streaming Kitty APC path and constrained action boundary:** Add a streaming/chunked APC path in `harbor-parser` specifically for Kitty graphics (`ESC _ G ... ST`) so payloads are not capped at `MAX_STRING_BYTES = 4096`, while preserving the `4096`-byte ceiling for other string families (`DCS`, `PM`, `SOS`, non-graphics `APC`) and guaranteeing zero text leakage on overflow, malformed frames, or `CAN`/`SUB` cancellation. The protocol decoder emits constrained typed actions only and never gains arbitrary `Screen` or GPU mutation.
3. **Direct-transfer static subset and strict resource budgets:**
   - First delivery supports direct transfer (`t=d`), chunking (`m=0/1`), formats `f=32` (RGBA), `f=24` (RGB), and `f=100` (PNG), optional `o=z` (zlib decompression), actions `a=q` / `a=t` / `a=T` / `a=p` / `a=d`, and quiet modes `q=0/1/2`. File/temp-file/shared-memory transfers (`t=f`/`t=t`/`t=s`), implicit file access, animation, complex placements, Unicode placeholders, and Sixel are excluded and rejected safely.
   - Enforce hard bounds: per-image encoded payload `<= 16 MiB`, decoded dimensions `<= 4096×4096`, and decoded RGBA `<= 16 MiB` (reject with standard Kitty error); per-session `ImageStore`/`PlacementModel` `<= 64 MiB`, `<= 128` images, and `<= 256` active placements (evict oldest LRU image and cascade-delete dependent placements); frontend `ImageLayer` GPU residency `<= 128 MiB` LRU (active/visible panes only).
4. **Buffer-local placement and z-order semantics:** Primary placements bind to logical `ContentAnchor`s ([ADR 0042](./0042-content-anchors-and-buffer-specific-resize.md)), scroll with content, stay unstretched across width reflow (clipping viewport overflow), and are reclaimed when their anchor line is evicted from history. Alternate-screen placements are isolated per [ADR 0102](./0102-buffer-local-alternate-screen-ownership.md), resize/clip rectangularly, and clear immediately on alternate-screen exit. `a=d`, `RIS`, pane close, and session close reclaim images/placements immediately; rendering uses two z-order bands (`z < 0` below text, `z >= 0` above text).
5. **Versioned client-server incremental image sync:** Bump `harbor-ipc` `PROTOCOL_VERSION` from `2` to `3` ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)). `TerminalProjection` carries lightweight placement descriptors (`image_id`, `image_revision`, geometry, z-band, clip), while decoded image blobs transfer incrementally on demand and re-sync automatically after client detach/reattach, keeping frames below `MAX_FRAME_BYTES` (`64 MiB`).

## Consequences

- Keeps `harbor-terminal` core buildable and testable without `wgpu` (`--no-default-features`) while preventing unbounded memory or VRAM growth under `yazi`-style image previews.
- Preserves fast incremental cell projections by separating lightweight placement descriptors from bulk pixel transfer.
- Requires coordinated `harbor-ipc` `PROTOCOL_VERSION` `2 -> 3` upgrades across `harbor-server` and `harbor` clients, plus multi-chunk Windows/WSL runtime traces before closing `#163`.
