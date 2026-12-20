# Multi-Pane Render Memory Optimization

**Source:** [Spec 0066 — Multi-Pane Render Memory Optimization](../../spec/0066-multi-pane-render-memory-optimization.md), [ADR 0125](../../adr/0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md)
**Ticket folder:** `.grimoire/ticket/0005-multi-pane-render-memory-optimization/`

## Overview

Eliminate per-pane duplication of heavy render resources in `harbor.exe` (`Offscreen` D3D11 WARP + Direct2D device, monochrome `GlyphAtlas`, color `ColorAtlas`, `wgpu::RenderPipeline`s, CPU staging scratch, and Kitty image VRAM budget), introduce dynamic power-of-two atlas growth, and switch background tabs to an active-only lazy GPU lifecycle.

## Delivery Surfaces

- `crates/harbor-text` (`src/atlas.rs`, `src/backend/dwrite/sequence.rs`)
- `crates/harbor-widget` (`src/renderer/widget_text_atlas.rs`)
- `crates/harbor-terminal` (`src/render/pipeline.rs`, `text.rs`, `color_atlas.rs`, `sequence.rs`, `image.rs`, `background.rs`, `scrollbar.rs`)
- `crates/harbor-app` (`src/terminal_view.rs`, `src/terminal_view/remote.rs`, `src/terminal_view/draw.rs`)
- `src` (`src/remote_session/pane_registry.rs`, `src/remote_session.rs`)

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | `SharedTerminalRenderResources` and `GpuGlyphAtlas` depend on `GlyphAtlas` dynamic `side()`/revision API and shared `Offscreen` presenter |
| T0002 | T0003 | `RemotePaneRegistry` and lazy `TerminalWidgetBridge` lifecycle depend on `SharedTerminalRenderResources` and detached/reattachable `TerminalRenderPipeline` state |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001, T0002 | Both touch glyph atlas upload/revision contracts (`crates/harbor-text` vs `crates/harbor-terminal` & `crates/harbor-widget`) | Land T0001's `GlyphAtlas` API (`side()`, resize/repack revision) and `WidgetTextAtlas` adaptation first before refactoring `harbor-terminal`'s `Text` layer in T0002 |
| T0002, T0003 | `TerminalRenderPipeline` constructor/prepare/font-swap signatures used by `TerminalWidgetBridge` and `RemotePaneRegistry` | Stabilize `SharedTerminalRenderResources` + `TerminalRenderPipeline` API in T0002 before wiring lazy attach/detach in T0003 |

## Recommended Order

Execute strictly in dependency order: **T0001 → T0002 → T0003**. Each ticket is independently buildable and verifiable via unit and `dx12-warp` GPU tests.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-shared-offscreen-d3d11-d2d-and-dynamic-glyph-atlas.md](./T0001-shared-offscreen-d3d11-d2d-and-dynamic-glyph-atlas.md) | Thread/process-shared D3D11 WARP + D2D1 `Offscreen` presenter and dynamic `512→2048` `GlyphAtlas` with `WidgetTextAtlas` compatibility |
| T0002 | [T0002-dynamic-color-atlas-and-shared-terminal-render-resources.md](./T0002-dynamic-color-atlas-and-shared-terminal-render-resources.md) | Dynamic `ColorAtlas` (`256/512→1024`) and `SharedTerminalRenderResources` shared across `TerminalRenderPipeline` instances |
| T0003 | [T0003-window-shared-resources-and-lazy-inactive-tab-lifecycle.md](./T0003-window-shared-resources-and-lazy-inactive-tab-lifecycle.md) | Window-owned `SharedTerminalRenderResources`, active-tab-only lazy GPU pane lifecycle, and single-swap atomic font reload |
