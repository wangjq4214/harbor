# Bounded Image Store and Buffer-Local Placements

**Ticket ID:** T0002
**Source:** [Spec 0058](../../spec/0058-transport-gated-static-kitty-graphics.md), GitHub Issues #163 and #177, [ADR 0118](../../adr/0118-transport-gated-static-kitty-graphics.md), [ADR 0042](../../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0102](../../adr/0102-buffer-local-alternate-screen-ownership.md)
**Status:** Todo

## Goal

Implement the GPU-independent session `ImageStore` and buffer-local `PlacementModel` inside `harbor-terminal`, enforcing per-session budgets, primary `ContentAnchor` scroll/reflow/eviction semantics, alternate-screen isolation, cleanup triggers, and lightweight placement projection descriptors.

## Affected Surfaces

- `crates/harbor-terminal/src/graphics/store.rs` and `placement.rs` (new modules under `--no-default-features`)
- `crates/harbor-terminal/src/screen.rs`, `screen/resize.rs`, `normal_buf.rs`, `parser/handlers.rs` (wire `GraphicsAction` execution, `RIS`, erase/scrollback eviction, alt-screen enter/exit, resize hooks)
- `crates/harbor-terminal/src/model.rs` and `update.rs` (lightweight placement descriptors and image inventory revision in `TerminalProjection`)

## Approach

- Own `ImageStore` per session with hard ceilings (`64 MiB` aggregate decoded RGBA, `128` images max) and deterministic LRU eviction that cascade-deletes dependent placements when an image is evicted.
- Own `PlacementModel` per screen buffer (`256` active placements max across session), supporting two z-order bands (`z < 0` below text, `z >= 0` above text) ordered by `(z, placement_order)`:
  - **Primary buffer:** bind placements to `ContentAnchor` ([ADR 0042](../../adr/0042-content-anchors-and-buffer-specific-resize.md)), translate vertically on scroll, keep logical anchor unstretched across width reflow (clipping overflow), and reclaim placements when anchor lines are evicted from scrollback.
  - **Alternate buffer:** isolate per [ADR 0102](../../adr/0102-buffer-local-alternate-screen-ownership.md), clip/drop out-of-bounds areas on rectangular resize, and clear alt-screen placements immediately on exit without touching primary state.
- Handle `a=d` delete selectors, `RIS` (`ESC c`), erase operations clearing anchored lines, and session close reclamation; expose only lightweight placement descriptors (`image_id`, `image_revision`, geometry, z-band, clip) plus a queryable store delta/snapshot API on `TerminalProjection`.

## Dependencies and Coordination

- **Blocked by:** `T0001` (requires `GraphicsAction` stream from decoder).
- **Blocks:** `T0003`, `T0004`, `T0005`.
- **Coordination risks:** Defines the `TerminalProjection` placement descriptor types consumed by `T0003` (IPC DTOs) and `T0004` (`ImageLayer` renderer); keep descriptors renderer-neutral and stable.

## Acceptance

- [ ] `ImageStore` enforces `64 MiB` / `128`-image limits with LRU eviction and cascade-deletes dependent placements; `PlacementModel` enforces `256`-placement limit.
- [ ] Primary placements track `ContentAnchor` across scroll and reflow without distortion, and reclaim cleanly on history eviction; alternate-screen placements isolate cleanly and clear on alt-screen exit.
- [ ] `a=d`, `RIS` (`ESC c`), erase, and session close reclaim images and placements with zero leaked memory.
- [ ] `harbor-terminal` compiles and passes headless model/property tests under `--no-default-features` (`pwsh -NoLogo -NoProfile -File scripts/dev/test_cargo.ps1 --locked -p harbor-terminal --no-default-features`).

## Out of Scope

- Wire IPC framing/sync (`T0003`) and `wgpu` texture upload/rendering (`T0004`).
