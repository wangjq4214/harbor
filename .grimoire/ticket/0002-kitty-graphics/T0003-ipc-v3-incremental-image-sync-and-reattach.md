# IPC v3 Incremental Image Sync and Detach/Reattach

**Ticket ID:** T0003
**Source:** [Spec 0058](../../spec/0058-transport-gated-static-kitty-graphics.md), GitHub Issues #163 and #177, [ADR 0118](../../adr/0118-transport-gated-static-kitty-graphics.md), [ADR 0115](../../adr/0115-client-server-architecture-and-resident-tray-daemon.md)
**Status:** Todo

## Goal

Upgrade `harbor-ipc` to `PROTOCOL_VERSION` 3 to transport lightweight placement descriptors inside `TerminalProjectionDto` alongside incremental image blob uploads/evictions, stale-session filtering, and automatic reattach resynchronization between `harbor-server` and `harbor-app`.

## Affected Surfaces

- `crates/harbor-ipc/src/lib.rs`, `protocol.rs`, `codec.rs` (bump `PROTOCOL_VERSION` `2 -> 3`, placement descriptor DTOs, image blob sync/eviction/request messages)
- `crates/harbor-server/src/workspace.rs`, `runtime.rs` (track per-client synced image revisions, emit incremental blobs/evictions on demand, resync surviving images on attach/reattach, reclaim on session/pane close)
- `crates/harbor-app/src/terminal_view.rs` and client image cache bridge (receive/validate blobs by live `SessionId`, ignore stale-session updates, release client cache on detach)

## Approach

- Keep `TerminalProjectionDto` free of raw RGBA payloads; include only lightweight placement descriptors (`image_id`, `image_revision`, geometry, z-band, clip) so idle or cell-only updates stay fast ([ADR 0094](../../adr/0094-mutation-revisions-and-incremental-terminal-updates.md)).
- Transfer new or requested decoded image blobs incrementally (each `<= 16 MiB` decoded RGBA, safely within `MAX_FRAME_BYTES = 64 MiB`) and notify the client on `ImageStore` eviction or session close.
- Validate live `SessionId` and `image_revision` on every client update so closed/stale panes cannot inject or retain orphaned textures, and resync surviving active images automatically when `harbor.exe` reattaches to `harbor-server.exe`.

## Dependencies and Coordination

- **Blocked by:** `T0002` (requires `ImageStore` / `PlacementModel` and `TerminalProjection` descriptors).
- **Blocks:** `T0005`.
- **Coordination risks:** Shares `crates/harbor-terminal/src/model.rs` descriptor shape with `T0004`; can execute in parallel with `T0004` once `T0002` lands.

## Acceptance

- [ ] `harbor-ipc` `PROTOCOL_VERSION` is bumped to `3` with roundtrip codec tests for placement descriptors and image blob/eviction messages well within `MAX_FRAME_BYTES`.
- [ ] `harbor-server` transfers active image blobs incrementally and resyncs surviving images cleanly after client detach and reattach.
- [ ] Stale-session image updates/evictions and pane/session close cleanup never leak across panes or retain closed-session images.
- [ ] `harbor-ipc`, `harbor-server`, and `harbor-app` tests pass under `pwsh -NoLogo -NoProfile -File scripts/dev/test_cargo.ps1 --locked -p harbor-ipc -p harbor-server -p harbor-app`.

## Out of Scope

- `wgpu` texture creation and shader rendering (`T0004`).
- Multi-chunk ConPTY probe traces and `yazi` runtime verification (`T0005`).
