# Multi-Pane Render Memory Optimization

**Spec ID:** 0066
**Status:** Implemented (commits cd5e084, 7828017, ce2de2c); manual Windows memory spot-check outstanding
**Date:** 2026-12-20
**Sources:** [ADR 0125](../adr/0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md)

## Implemented Contract Summary

Window-shared `SharedTerminalRenderResources` (single `FontBook`, shared D3D11 WARP + Direct2D `Offscreen` presenter, dynamic power-of-two `GlyphAtlas` `512 -> 1024 -> 2048` and `ColorAtlas` `256/512 -> 1024` with revision invalidation, shared `wgpu::RenderPipeline`s, shared CPU staging scratch, and a window-wide `128 MiB` Kitty image VRAM LRU cache), active-tab-only lazy GPU pane lifecycle, and atomic single-swap font reload/zoom are implemented across `harbor-text`, `harbor-terminal`, `harbor-widget`, `harbor-app`, and `src/remote_session/pane_registry.rs`. Architectural constraints and domain definitions are preserved in [ADR 0125](../adr/0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md) and [CONTEXT.md](../CONTEXT.md#shared-terminal-render-resources).

## Outstanding Manual Verification

Automated unit and `HARBOR_TEST_GPU=dx12-warp` GPU tests verify shared `Offscreen` creation, dynamic atlas growth/repacking, shared Kitty image VRAM eviction, atomic font swap, and lazy active-tab-only pipeline attachment/detachment. The following manual spot-check remains pending:

- Manual Windows process memory verification (`Get-Process harbor*` / `PrivateMemorySize64`) with 5-10 open panes confirming elimination of per-pane WARP/atlas memory multiplication.
