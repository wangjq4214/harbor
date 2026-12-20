# Dynamic ColorAtlas and SharedTerminalRenderResources

**Ticket ID:** T0002
**Source:** [Spec 0066](../../spec/0066-multi-pane-render-memory-optimization.md), [ADR 0125](../../adr/0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md)
**Status:** Done

## Goal

Convert `ColorAtlas` to dynamic power-of-two sizing (`256/512 → 1024`) and introduce window-level `SharedTerminalRenderResources` in `harbor-terminal` so multiple `TerminalRenderPipeline` instances share one `FontBook`, one scalar `GlyphAtlas`/`GpuGlyphAtlas`, one `ColorAtlas`/`ColorGpu`, one set of `wgpu::RenderPipeline`s, one CPU staging scratch buffer, and one `128 MiB` Kitty image VRAM LRU cache.

## Affected Surfaces

- `crates/harbor-terminal/src/render/color_atlas.rs` (`ColorAtlas`, `COLOR_ATLAS_SIDE`)
- `crates/harbor-terminal/src/render/sequence.rs` (`SequenceLayer`, `ColorGpu`)
- `crates/harbor-terminal/src/render/text.rs` (`Text`, `GpuGlyphAtlas`)
- `crates/harbor-terminal/src/render/image.rs` (`ImageLayer`, `MAX_GPU_IMAGE_VRAM_BYTES`)
- `crates/harbor-terminal/src/render/background.rs` (`Background`), `scrollbar.rs` (`Scrollbar`)
- `crates/harbor-terminal/src/render/pipeline.rs` (`TerminalRenderPipeline`, new `SharedTerminalRenderResources`)

## Approach

- Update `ColorAtlas` (`crates/harbor-terminal/src/render/color_atlas.rs`) to start at a small power-of-two side (`256` or `512`) and grow by powers of two up to `COLOR_ATLAS_SIDE` (`1024`) when tiles overflow; update `ColorGpu` to resize/recreate its RGBA8 texture and bind group on growth and signal full UV invalidation.
- Define UI-thread-bound `SharedTerminalRenderResources` (held via `Rc<RefCell<...>>` or equivalent UI-thread shared handle) owning:
  - `FontBook`
  - Monochrome `GlyphAtlas` + `GpuGlyphAtlas` + monotonic revision
  - Color `ColorAtlas` + `ColorGpu` + monotonic revision
  - Compiled `RenderPipeline`s (`colored_quad`, `text`, `sequence`, `scrollbar`, `image`) and shared `BindGroupLayout`s / `Sampler`s
  - Shared CPU `staging` scratch vectors reused sequentially during pane `prepare`
  - Window-shared Kitty image texture LRU cache bounded by `MAX_GPU_IMAGE_VRAM_BYTES` (`128 MiB`), keyed per `(session_or_owner_id, image_id, revision)` so pane retirement/retention evicts cleanly without cross-pane ID collisions
- Refactor `TerminalRenderPipeline` and its layers (`Text`, `Background`, `SequenceLayer`, `Scrollbar`, `ImageLayer`) to accept `SharedTerminalRenderResources` instead of owning per-pane fonts, atlases, pipelines, or image VRAM budgets.
- Track last-seen scalar and color atlas revisions per pane `TerminalRenderPipeline`; whenever a shared atlas grows or repacks (even triggered by another pane), affected panes detect the revision mismatch on `prepare`/`draw` and rebuild their UVs against the current atlas.
- Support single-swap atomic font/scale preparation (`ADR 0059`) at the `SharedTerminalRenderResources` level so replacing fonts prepares one new bundle instead of N per-pane pipelines.

## Dependencies and Coordination

- **Blocked by:** T0001 (requires dynamic `GlyphAtlas` `side()`/revision API and shared `Offscreen`).
- **Blocks:** T0003 (`RemotePaneRegistry` and lazy tab lifecycle consume `SharedTerminalRenderResources`).
- **Coordination risks:** Existing unit/GPU tests in `crates/harbor-terminal` instantiate `TerminalRenderPipeline::new(...)` directly; keep a convenience test/standalone constructor backed by a local `SharedTerminalRenderResources` or update test helpers cleanly without breaking public crate contracts.

## Acceptance

- [x] `ColorAtlas` starts at `<= 512×512` (lazy on first emoji) and grows by powers of two up to `1024×1024` (`COLOR_ATLAS_SIDE`) with GPU texture resize.
- [x] Multiple `TerminalRenderPipeline` instances sharing one `SharedTerminalRenderResources` share a single `FontBook`, single scalar/color GPU atlas texture, single set of `wgpu::RenderPipeline`s, and shared staging scratch.
- [x] When Pane A triggers a glyph/color atlas growth or repack, Pane B detects the revision increment and rebuilds its vertex UVs before rendering without stale glyphs.
- [x] Shared Kitty image cache enforces the `128 MiB` `MAX_GPU_IMAGE_VRAM_BYTES` LRU ceiling across all panes combined, and retiring/clearing one pane drops only that pane's textures.
- [x] `harbor-terminal` unit tests and `dx12-warp` GPU tests pass.

## Out of Scope

- Inactive-tab lazy creation/destruction in `RemotePaneRegistry` and `TerminalWidgetBridge` (covered by T0003).
- Modifying `NormalBuf` history retention (`ADR 0073`/`0075`).
