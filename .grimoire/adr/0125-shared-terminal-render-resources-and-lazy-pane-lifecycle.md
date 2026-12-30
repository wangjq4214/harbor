# Shared Terminal Render Resources and Lazy Pane Lifecycle

**Status:** Active
**Date:** 2026-12-20
**Applies to:** `crates/harbor-terminal/src/render/shared.rs`, `crates/harbor-text/src/atlas.rs`, `src/remote_session/pane_registry.rs`, `src/remote_session/font_state.rs`, `src/remote_session/topology_sync.rs`
**Enforced by:** `crates/harbor-text/src/atlas/tests.rs`, `crates/harbor-terminal/src/render/pipeline/tests/gpu.rs`
**Revisit when:** Frontend rendering returns to per-pane FontBook/WARP/atlas ownership or eager GPU buffers on background tabs.
**Note (2026-12-30):** `TerminalFontState` moved into `src/remote_session/font_state.rs`, lazy renderer attachment/detachment moved into `src/remote_session/topology_sync.rs`, and unit/GPU tests moved into `src/remote_session/pane_registry/tests.rs`.

## Context

Under the client-server architecture ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)), the frontend (`harbor.exe`) constructs a `TerminalRenderPipeline` and `FontBook` for every session across all tabs in `RemotePaneRegistry` (`src/remote_session/pane_registry.rs`). Each pane independently owns:

- A `FontBook` (`DwriteState`), whose `SequencePresenter` lazily creates an independent `D3D11CreateDevice(D3D_DRIVER_TYPE_WARP)` + `D2D1CreateDevice` + offscreen bitmaps (`crates/harbor-text/src/backend/dwrite/sequence.rs`) on first emoji presentation.
- A fixed `2048×2048` CPU+GPU monochrome `GlyphAtlas` (`crates/harbor-text/src/atlas.rs`, `crates/harbor-terminal/src/render/text.rs`) and, once emoji are used, a fixed `1024×1024` CPU+GPU `ColorAtlas` (`crates/harbor-terminal/src/render/color_atlas.rs`).
- Duplicate `wgpu::RenderPipeline`s, `BindGroupLayout`s, `Sampler`s, per-layer CPU `staging` buffers, and an independent `128 MiB` Kitty image VRAM LRU budget ([ADR 0054](./0054-color-emoji-offscreen-presentation.md)).

Creating 5–10 panes multiplies these window-invariant resources N-fold, even for background tabs that are not currently visible.

## Decision

- **Window-level `SharedTerminalRenderResources`:** All panes in a frontend window share a single UI-thread-bound render resource bundle owning one `FontBook`, one monochrome `GlyphAtlas` + `GpuGlyphAtlas`, one emoji `ColorAtlas` + `ColorGpu`, one shared set of `wgpu::RenderPipeline`s / `BindGroupLayout`s / `Sampler`s, a shared CPU staging scratch buffer, and a single window-wide Kitty image VRAM LRU budget (`MAX_GPU_IMAGE_VRAM_BYTES` = 128 MiB).
- **Shared D3D11 WARP + Direct2D offscreen presenter:** Share the `Offscreen` D3D11 WARP device, D2D1 device/context, and target/readback bitmaps across font sessions on the UI thread rather than creating one WARP/D2D1 device per pane or per `FontBook`.
- **Dynamic power-of-two atlas growth:** Replace fixed worst-case initial atlas allocations with small-start power-of-two textures/backing stores that double only on demand up to their existing ceilings: `GlyphAtlas` grows `512 → 1024 → 2048`, and `ColorAtlas` grows `256/512 → 1024`. Atlas growth or repack increments a revision counter so panes rebuild affected vertex UVs and rebind cleanly. `harbor-widget`'s `WidgetTextAtlas` consumes the same dynamic `GlyphAtlas` contract.
- **Active-tab-only lazy GPU pane lifecycle:** Background (inactive) tabs retain only lightweight `RemoteTerminalHandle` projection state with zero GPU vertex buffers. Panes instantiate `TerminalRenderPipeline` vertex state lazily on tab activation and release GPU vertex buffers when switching away, reconstructing visible geometry in one frame against the warm shared atlases on return.
- **Single-swap atomic font reload and zoom:** Live font family/size changes ([ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md)) prepare one replacement `SharedTerminalRenderResources` candidate, swap it atomically once, and invalidate active pane projections without duplicating N per-pane pipelines.
- **Preserve core & visual semantics:** Keeps `harbor-terminal` core GPU-independent ([ADR 0045](./0045-gpu-independent-terminal-core-boundary.md)) and preserves emoji sequence fitting/clipping ([ADR 0054](./0054-color-emoji-offscreen-presentation.md)) and Nerd Font overflow rendering.

## Consequences

- Per-pane resident frontend memory drops from tens of megabytes (dominated by per-pane WARP/D2D1 devices and duplicated 2048×2048 / 1024×1024 atlases) to lightweight per-pane vertex buffers for visible panes only, while inactive tabs hold zero GPU vertex state.
- Shared atlases increase glyph cache hit rates across newly opened panes and splits, and font/config reloads avoid N-way pipeline duplication peaks.
- Atlas growth/repack and tab activation require explicit revision tracking and one-frame vertex rebuilds when UV layouts change or when switching back to a previously deactivated tab.
