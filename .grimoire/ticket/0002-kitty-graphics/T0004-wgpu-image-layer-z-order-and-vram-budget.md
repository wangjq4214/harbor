# wgpu Image Layer, Two-Band Z-Order, and VRAM Budget

**Ticket ID:** T0004
**Source:** [Spec 0058](../../spec/0058-transport-gated-static-kitty-graphics.md), GitHub Issues #163 and #177, [ADR 0118](../../adr/0118-transport-gated-static-kitty-graphics.md), [ADR 0045](../../adr/0045-gpu-independent-terminal-core-boundary.md)
**Status:** Todo

## Goal

Add an isolated `ImageLayer` inside `TerminalRenderPipeline` (`renderer` feature) that manages a `128 MiB` GPU LRU texture cache and draws clipped static image placements across two z-order bands (`z < 0` below text, `z >= 0` above text).

## Affected Surfaces

- `crates/harbor-terminal/src/render/image.rs` (new GPU texture cache & textured-quad shader/pipeline under `#[cfg(feature = "renderer")]`)
- `crates/harbor-terminal/src/render/pipeline.rs` (integrate below-text and above-text `ImageLayer` draw calls in render pass order, pane viewport clipping, and eviction/cleanup hooks)
- `crates/harbor-app/src/terminal_view.rs` (forward synced image blobs and visibility/pane-close signals to `TerminalRenderPipeline`)

## Approach

- Keep GPU textures bounded by a `128 MiB` LRU residency cache: upload only images referenced by active/visible panes, drop textures immediately on store eviction, pane close, or GUI detach, and evict least-recently-drawn textures under hidden-pane pressure.
- Render placements in deterministic `(z, placement_order)` order split across two pass positions: `z < 0` after cell backgrounds and before text/decorations, and `z >= 0` after text/decorations (respecting cursor/selection readability and pane scissor/clip bounds).
- Keep `--no-default-features` compilation untouched; all `wgpu` types remain strictly gated behind the `renderer` feature.

## Dependencies and Coordination

- **Blocked by:** `T0002` (requires `TerminalProjection` placement descriptors and store revision identity).
- **Blocks:** `T0005`.
- **Coordination risks:** Coordinates with `T0003` on feeding client-synced image blobs into `TerminalWidgetBridge` / `TerminalRenderPipeline`; can execute in parallel with `T0003` using local `Terminal` image blobs first.

## Acceptance

- [ ] `ImageLayer` renders below-text (`z < 0`) and above-text (`z >= 0`) placements in deterministic order with accurate cell geometry and pane-bounds clipping.
- [ ] GPU texture residency stays strictly `<= 128 MiB`, evicting LRU textures and reclaiming textures on image deletion, pane close, or detach.
- [ ] `harbor-terminal` builds both with `--no-default-features` and with `--features renderer`, and renderer/GPU tests pass.

## Out of Scope

- Protocol decoding (`T0001`), buffer-local `PlacementModel` (`T0002`), and IPC v3 serialization (`T0003`).
