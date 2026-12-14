# Transport-Gated Static Kitty Graphics

**Source:** [Spec 0058](../../spec/0058-transport-gated-static-kitty-graphics.md), GitHub Issues #163 and #177 (parent #151), [ADR 0118](../../adr/0118-transport-gated-static-kitty-graphics.md), `docs/verification/0171-conpty-codepage-extension-probes.md`
**Ticket folder:** `.grimoire/ticket/0002-kitty-graphics/`

## Overview

Deliver gated static direct-transfer (`t=d`, `m=0/1`, `f=24/32/100`, `o=z`, `a=q/t/T/p/d`) Kitty graphics on Windows strictly for the verified **Native Windows VT Input** (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and **direct WSL** transport paths, preserving `harbor-terminal` GPU independence ([ADR 0045](../../adr/0045-gpu-independent-terminal-core-boundary.md)), primary `ContentAnchor` reflow ([ADR 0042](../../adr/0042-content-anchors-and-buffer-specific-resize.md)), buffer-local alternate-screen isolation ([ADR 0102](../../adr/0102-buffer-local-alternate-screen-ownership.md)), and client-server incremental IPC (`PROTOCOL_VERSION` 3, [ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).

## Delivery Surfaces

- **Streaming APC parser & fuzz/property safety:** `crates/harbor-parser/src/core.rs`, `perform.rs`, `params.rs`, `fuzz/`
- **Graphics protocol decoder, bounded store & buffer-local placements:** `crates/harbor-terminal/src/parser/handlers.rs`, `graphics/` (decoder, `ImageStore`, `PlacementModel`), `screen.rs`, `model.rs`, `update.rs` (`--no-default-features`)
- **Client-server IPC v3 image sync & lifecycle:** `crates/harbor-ipc/src/lib.rs`, `protocol.rs`, `codec.rs`; `crates/harbor-server/src/workspace.rs`, `runtime.rs`; `crates/harbor-app/src/terminal_view.rs`
- **GPU image layer & VRAM LRU cache:** `crates/harbor-terminal/src/render/pipeline.rs`, `image.rs` (`renderer` feature)
- **Windows/WSL multi-chunk runtime probes, `yazi` evidence & documentation:** `crates/harbor-terminal/examples/conpty_transport_probe.rs`, `crates/harbor-pty/examples/conpty_native_child.rs`, `scripts/terminal/verify_extension_transport.py`, `docs/verification/`, `docs/terminal/vt.md`, `docs/terminal/compatibility.md`, `docs/developer/roadmap.md`

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| `T0001` | `T0002` | `ImageStore` and `PlacementModel` consume validated `GraphicsAction`s from the streaming APC parser and decoder |
| `T0002` | `T0003` | IPC v3 image sync and projection descriptors serialize `ImageStore` blobs and `PlacementModel` descriptors |
| `T0002` | `T0004` | `ImageLayer` renders `PlacementModel` descriptors and synced image blobs from `TerminalProjection` |
| `T0003` | `T0005` | End-to-end desktop/server validation requires IPC v3 client-server image sync and reattach recovery |
| `T0004` | `T0005` | Interactive `yazi` preview verification and support documentation require `wgpu` `ImageLayer` presentation |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| `T0003`, `T0004` | Shared `TerminalProjection` placement descriptor shape in `crates/harbor-terminal/src/model.rs` and `update.rs` | `T0002` defines the `TerminalProjection` placement descriptor types so `T0003` (IPC DTOs) and `T0004` (GPU `ImageLayer`) can proceed in parallel |
| `T0001`, `T0002` | Shared `crates/harbor-terminal/src/parser/handlers.rs` | `T0001` owns streaming APC routing to `GraphicsAction`; `T0002` connects `GraphicsAction` to `Screen` / `ImageStore` / `PlacementModel` |

## Recommended Order

1. `T0001` (Streaming Kitty APC parser + bounded static graphics decoder).
2. `T0002` (Session `ImageStore`, buffer-local `PlacementModel`, and `TerminalProjection` descriptors).
3. Run `T0003` (IPC v3 incremental image sync & reattach) and `T0004` (`wgpu` `ImageLayer`, two-band z-order, & `128 MiB` VRAM LRU) in parallel.
4. `T0005` (Multi-chunk ConPTY Native VT & direct WSL probes, `yazi` preview workload evidence, and documentation updates).

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| `T0001` | [T0001-streaming-apc-and-kitty-graphics-decoder.md](./T0001-streaming-apc-and-kitty-graphics-decoder.md) | Stream Kitty `G` APCs past `4096 B` without text leaks and decode `t=d`/`f=24,32,100`/`o=z` into bounded `GraphicsAction`s |
| `T0002` | [T0002-bounded-image-store-and-buffer-local-placements.md](./T0002-bounded-image-store-and-buffer-local-placements.md) | Manage `64 MiB` LRU `ImageStore`, buffer-local `PlacementModel` (primary `ContentAnchor` + alt-screen), and projection descriptors |
| `T0003` | [T0003-ipc-v3-incremental-image-sync-and-reattach.md](./T0003-ipc-v3-incremental-image-sync-and-reattach.md) | Upgrade `harbor-ipc` to `PROTOCOL_VERSION` 3 for incremental image blobs, evictions, stale-session filtering, and detach/reattach |
| `T0004` | [T0004-wgpu-image-layer-z-order-and-vram-budget.md](./T0004-wgpu-image-layer-z-order-and-vram-budget.md) | Render two-band (`z < 0`, `z >= 0`) clipped textures in `TerminalRenderPipeline` within a `128 MiB` VRAM LRU budget |
| `T0005` | [T0005-windows-wsl-runtime-evidence-and-docs.md](./T0005-windows-wsl-runtime-evidence-and-docs.md) | Capture Native VT & direct WSL multi-chunk and `yazi` preview evidence and update gated protocol/roadmap docs |
