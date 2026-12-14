# Streaming APC Framing and Kitty Graphics Decoder

**Ticket ID:** T0001
**Source:** [Spec 0058](../../spec/0058-transport-gated-static-kitty-graphics.md), GitHub Issues #163 and #177, [ADR 0118](../../adr/0118-transport-gated-static-kitty-graphics.md)
**Status:** Todo

## Goal

Replace the `MAX_STRING_BYTES = 4096` bottleneck specifically for Kitty graphics APC frames (`ESC _ G ... ST`) with a streaming parser callback path, and implement an incremental GPU-free decoder producing constrained `GraphicsAction`s with zero terminal text leakage.

## Affected Surfaces

- `crates/harbor-parser/src/core.rs`, `perform.rs`, `params.rs` (streaming Kitty APC dispatch keeping `MAX_STRING_BYTES = 4096` intact for non-graphics strings)
- `crates/harbor-terminal/src/parser/handlers.rs` and new `crates/harbor-terminal/src/graphics/decoder.rs` (incremental key=value, chunk `m=0/1`, base64, `f=24/32/100`, `o=z`, bounded `GraphicsAction` output)
- `crates/harbor-parser` & `crates/harbor-terminal` unit/property/fuzz tests (including `Cargo.toml` dependencies if `flate2`/`png` decoding helpers are wired in `harbor-terminal`)

## Approach

- Extend `VtHandler` (or add a dedicated streaming string path on `Parser`) so `ESC _ G` enters a streaming Kitty APC state that emits payload chunks incrementally up to `ST` without enforcing the `4096`-byte string cap, while preserving `MAX_STRING_BYTES = 4096` for `DCS`, `PM`, `SOS`, and non-`G` `APC`.
- Ensure `CAN` (`0x18`), `SUB` (`0x1A`), malformed headers, invalid base64, corrupt zlib/PNG streams, unsupported transfers (`t=f`, `t=t`, `t=s`), and payloads exceeding `16 MiB` encoded or `4096×4096` / `16 MiB` decoded abort staging, scan safely to `ST` with zero text leakage, and emit a standard Kitty error reply honoring `q=0/1/2`.
- Keep the decoder stateless with respect to `Screen` and `wgpu`, outputting only constrained `GraphicsAction` values (`Query`, `Transmit`, `Place`, `Delete`, `Reply`).

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** `T0002`, `T0003`, `T0004`, `T0005`.
- **Coordination risks:** Shares `crates/harbor-terminal/src/parser/handlers.rs` with `T0002`; `T0001` defines the `GraphicsAction` enum and routes Kitty APCs to the decoder.

## Acceptance

- [ ] `harbor-parser` streams `ESC _ G ... ST` payloads larger than `4096` bytes across arbitrary read boundaries while keeping `MAX_STRING_BYTES = 4096` for all other string families.
- [ ] Direct transfer (`t=d`), chunking (`m=1`/`m=0`), `f=32`/`f=24`/`f=100`, `o=z` (zlib), `a=q/t/T/p/d`, and `q=0/1/2` decode into constrained `GraphicsAction`s.
- [ ] `t=f`/`t=t`/`t=s` requests never access host files and fail safely with Kitty error replies (honoring `q`).
- [ ] Encoded `> 16 MiB`, decoded `> 4096×4096` or `> 16 MiB`, malformed payloads, and `CAN`/`SUB` interruptions never leak bytes into terminal text.
- [ ] Property/unit tests pass under `pwsh -NoLogo -NoProfile -File scripts/dev/test_cargo.ps1 --locked -p harbor-parser` and `-p harbor-terminal --no-default-features`.

## Out of Scope

- Session image storage, LRU eviction, placement anchors, IPC sync, and GPU rendering (`T0002`–`T0004`).
- Animation, Unicode placeholders, or Sixel.
