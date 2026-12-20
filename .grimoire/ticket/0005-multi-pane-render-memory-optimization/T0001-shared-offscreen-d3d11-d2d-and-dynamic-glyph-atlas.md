# Shared Offscreen D3D11/D2D Device and Dynamic GlyphAtlas

**Ticket ID:** T0001
**Source:** [Spec 0066](../../spec/0066-multi-pane-render-memory-optimization.md), [ADR 0125](../../adr/0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md)
**Status:** Done

## Goal

Eliminate per-`FontBook` D3D11 WARP + Direct2D `Offscreen` device creation and convert `GlyphAtlas` from a fixed `2048×2048` allocation (`4 MiB` CPU) to dynamic power-of-two growth (`512 → 1024 → 2048`), keeping `harbor-widget`'s `WidgetTextAtlas` fully compatible.

## Affected Surfaces

- `crates/harbor-text/src/backend/dwrite/sequence.rs` (`SequencePresenter`, `Offscreen`)
- `crates/harbor-text/src/atlas.rs` (`GlyphAtlas`, `AtlasStore`, `MAX_ATLAS_SIZE`)
- `crates/harbor-widget/src/renderer/widget_text_atlas.rs` (`WidgetTextAtlas`)
- `crates/harbor-terminal/src/render/text.rs` (`GpuGlyphAtlas` compatibility for existing `GlyphAtlas` callers until T0002)

## Approach

- Lift `Offscreen` (`D3D11CreateDevice(D3D_DRIVER_TYPE_WARP)` + `D2D1CreateDevice` + target/readback bitmaps) into a UI-thread-local shared handle (`thread_local!` with `Rc<RefCell<...>>` or fallible lazy init) reused by every `SequencePresenter` on the UI thread; preserve `offscreen_creations` diagnostic accuracy and retry behavior on init failure.
- Update `AtlasStore` / `GlyphAtlas` in `crates/harbor-text/src/atlas.rs` to start at `MIN_ATLAS_SIZE = 512` (`512×512`) and double (`512 → 1024 → 2048`, capped at `MAX_ATLAS_SIZE = 2048`) when shelf packing runs out of space before giving up.
- Expose current atlas dimensions (`width()` / `side()`) and a monotonic revision or resize/repack signal from `GlyphAtlas` so GPU owners know when to recreate their `R8Unorm` texture and upload all rows instead of assuming `MAX_ATLAS_SIZE` stride.
- Update `WidgetTextAtlas` (`crates/harbor-widget/src/renderer/widget_text_atlas.rs`) and `GpuGlyphAtlas` (`crates/harbor-terminal/src/render/text.rs`) to allocate at `atlas.side()` initially, recreate the `wgpu::Texture` + `BindGroup` when `atlas.side()` grows, and increment `WidgetTextAtlas` revision on growth/repack.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0002 (`SharedTerminalRenderResources` relies on `GlyphAtlas` dynamic sizing/revision and shared `Offscreen`).
- **Coordination risks:** `GlyphAtlas` is shared by both `harbor-terminal` and `harbor-widget`; ensure `WidgetTextAtlas` tests and `harbor-terminal` text atlas tests both pass after changing `AtlasStore` stride/sizing.

## Acceptance

- [x] Creating multiple `FontBook` instances and presenting emoji sequences on the same thread creates at most one `Offscreen` D3D11 WARP + Direct2D device.
- [x] `GlyphAtlas::new()` initially allocates `512×512` (`262,144` bytes) and dynamically grows `512 → 1024 → 2048` on demand without losing already-requested glyphs or exceeding `MAX_ATLAS_SIZE`.
- [x] `WidgetTextAtlas` grows its GPU texture cleanly when `GlyphAtlas` doubles size and bumps its revision so widget text quads rebuild UVs.
- [x] Unit tests in `harbor-text` and WARP GPU tests for `harbor-widget` (`WidgetTextAtlas`) pass under `dx12-warp`.

## Out of Scope

- Sharing `GlyphAtlas` or `RenderPipeline` across multiple terminal panes (covered by T0002).
- Lazy inactive-tab pane lifecycle (covered by T0003).
