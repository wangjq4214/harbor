# Multi-Pane Render Memory Optimization

**Spec ID:** 0066
**Status:** Draft
**Date:** 2026-12-20
**Sources:**
- [ADR 0125 — Shared Terminal Render Resources and Lazy Pane Lifecycle](../adr/0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md)
- [ADR 0054 — Color Emoji Offscreen Presentation](../adr/0054-color-emoji-offscreen-presentation.md)
- [ADR 0059 — Atomic Manual Reload and Terminal-Only Fonts](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md)
- [ADR 0115 — Client-Server Architecture and Resident Tray Daemon](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)
- Affected surfaces:
  - `src/remote_session/pane_registry.rs` (`RemotePaneRegistry`, `RemotePaneEntry`)
  - `crates/harbor-app/src/terminal_view.rs` (`TerminalWidgetBridge`)
  - `crates/harbor-terminal/src/render/pipeline.rs` (`TerminalRenderPipeline`)
  - `crates/harbor-terminal/src/render/text.rs` (`Text`, `GpuGlyphAtlas`)
  - `crates/harbor-terminal/src/render/color_atlas.rs` (`ColorAtlas`)
  - `crates/harbor-terminal/src/render/sequence.rs` (`SequenceLayer`)
  - `crates/harbor-terminal/src/render/image.rs` (`ImageLayer`, `MAX_GPU_IMAGE_VRAM_BYTES`)
  - `crates/harbor-terminal/src/render/background.rs` (`Background`), `scrollbar.rs` (`Scrollbar`)
  - `crates/harbor-text/src/atlas.rs` (`GlyphAtlas`, `AtlasStore`, `MAX_ATLAS_SIZE`)
  - `crates/harbor-text/src/backend/dwrite/sequence.rs` (`SequencePresenter`, `Offscreen`)
  - `crates/harbor-widget/src/renderer/widget_text_atlas.rs` (`WidgetTextAtlas`)

## Requirements

1. **Window-shared heavy render resources:** All panes hosted in a frontend window share a single UI-thread-bound `SharedTerminalRenderResources` bundle containing:
   - One `FontBook` (with shared `DwriteState` and a shared D3D11 WARP + Direct2D `Offscreen` presenter).
   - One monochrome `GlyphAtlas` + `GpuGlyphAtlas`.
   - One emoji `ColorAtlas` + `ColorGpu`.
   - One shared set of `wgpu::RenderPipeline`s, `BindGroupLayout`s, and `Sampler`s (`colored_quad`, `text`, `sequence`, `scrollbar`, `image`).
   - One shared CPU staging scratch buffer reused sequentially across pane `prepare` calls on the UI thread.
   - One window-wide Kitty image VRAM LRU cache bounded by `MAX_GPU_IMAGE_VRAM_BYTES` (`128 MiB`).
2. **Single D3D11 WARP + Direct2D offscreen device:** Creating additional panes or `FontBook` instances on the UI thread must not create additional `D3D11CreateDevice(D3D_DRIVER_TYPE_WARP)` or `D2D1CreateDevice` instances; existing emoji offscreen rendering reuses the shared `Offscreen` instance.
3. **Dynamic power-of-two atlas growth with revision invalidation:**
   - `GlyphAtlas` (`AtlasStore`) starts at `512×512` and grows by powers of two (`512 → 1024 → 2048`) up to `MAX_ATLAS_SIZE` (`2048`) when packed glyphs no longer fit; `GpuGlyphAtlas` recreates/resizes its `R8Unorm` texture on growth.
   - `ColorAtlas` starts at a small power-of-two size (`256×256` or `512×512`) and grows by powers of two up to `COLOR_ATLAS_SIDE` (`1024`) on overflow; `ColorGpu` resizes its RGBA8 texture accordingly.
   - Any atlas growth or repack increments a revision counter observed by panes (and `WidgetTextAtlas`) before draw/prepare so vertex UVs and bind groups are rebuilt consistently without stale coordinates.
4. **Active-tab-only lazy GPU pane lifecycle:**
   - Background (inactive) tabs retain only lightweight `RemoteTerminalHandle` projection state and hold zero per-pane GPU vertex buffers or `TerminalRenderPipeline` instances.
   - Newly opened background panes do not allocate GPU render pipelines/vertex buffers until activated.
   - Deactivating a tab releases its panes' GPU vertex state; reactivating a tab reconstructs visible pane vertex buffers in a single frame from cached `TerminalProjection` against the already-warm shared atlases.
5. **Atomic single-swap font reload and zoom:** Live font family/size changes and font zoom actions prepare one new replacement `SharedTerminalRenderResources` candidate (`ADR 0059`), commit it atomically in a single swap, and invalidate active pane projections without preparing N parallel full pipeline copies.
6. **Rendering parity:** Emoji sequence fitting/clipping (`ADR 0054`), Nerd Font natural overflow (`ADR 0093`), selection, decorations, box drawing, cursor, and Kitty image z-ordering remain visually unchanged.

## Solution

Split `TerminalRenderPipeline` into:
1. Window-owned `SharedTerminalRenderResources` (held by `RemotePaneRegistry` in `harbor` and passed to `TerminalRenderPipeline` / `TerminalWidgetBridge` on the UI thread using `Rc<RefCell<...>>` compatibility matching `DwriteState`).
2. Per-pane `TerminalRenderPipeline` lightweight vertex state (holding only pane-specific geometry/palette/selection/viewport and vertex buffers for `Background`, `Text`, `Decoration`, `BoxDrawing`, `Highlights`, `Selection`, `Cursor`, `Scrollbar`, and per-pane placement draw lists referencing the shared `ImageLayer` texture cache).

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Shared Offscreen & Dynamic Atlas | `harbor-text` (`Offscreen`, `GlyphAtlas`) → `harbor-terminal`, `harbor-widget` | UI-thread access; valid `FontBook` / raster requests | Shared D3D11 WARP + D2D1 `Offscreen` instance; `GlyphAtlas` starting at `512×512` growing power-of-two to `2048×2048` with `side()` and revision/repack signal |
| Shared Terminal Render Bundle | `SharedTerminalRenderResources` → `TerminalRenderPipeline` (`harbor-terminal`) | Single `wgpu::Device`, `Queue`, `TextureFormat`, `FontBook`, `TextMetrics` | Shared `GlyphAtlas`/`GpuGlyphAtlas`, `ColorAtlas`/`ColorGpu`, compiled `RenderPipeline`s, `BindGroupLayout`s, `Sampler`s, shared CPU staging `Vec`, shared `128 MiB` Kitty image LRU cache, and monotonic atlas revisions |
| Active-Tab Lazy Pane Lifecycle | `RemotePaneRegistry` (`harbor`) → `TerminalWidgetBridge` (`harbor-app`) | Active tab IDs & topology updates | Lazy creation of `TerminalRenderPipeline` only for active tab panes; immediate release of GPU vertex buffers on tab deactivation; single-frame reconstruction on tab reactivation; single-swap atomic font reload |

## End-to-End Tests

### Multi-pane creation shares one WARP/D2D1 device and shared atlases
- **Given:** A running `harbor` frontend connected to `harbor-server`.
- **When:** 5–10 panes (splits and tabs) are opened and display ASCII, CJK, and emoji sequences.
- **Then:** Only one `Offscreen` D3D11 WARP/D2D1 device, one monochrome glyph atlas, one color emoji atlas, and one set of terminal `RenderPipeline`s are created in the frontend window; `harbor` private memory remains bounded by shared atlas sizes plus lightweight per-pane vertex state for visible panes.

### Dynamic atlas growth across multiple visible panes
- **Given:** Multiple visible split panes sharing `GlyphAtlas` (starting at `512×512`) and `ColorAtlas` (starting at `256×256` or `512×512`).
- **When:** Panes render enough distinct glyphs and emoji sequences to trigger `512 → 1024 → 2048` scalar growth and color atlas growth.
- **Then:** Each atlas resizes its GPU texture and increments its revision; every visible pane detects the revision change, rebuilds vertex UVs against the new atlas layout, and renders without corrupted glyphs or stale UVs. `WidgetTextAtlas` also handles dynamic `GlyphAtlas` growth cleanly.

### Inactive tab lazy creation and GPU release
- **Given:** A window with multiple tabs containing split panes, where Tab A is active and Tab B is inactive.
- **When:** A new pane is created in background Tab B, or the user switches from Tab A to Tab B and back.
- **Then:** Inactive tabs retain zero per-pane GPU vertex buffers (`TerminalRenderPipeline` detached/dropped); activating Tab B reconstructs its panes' GPU vertex state in one frame from cached `TerminalProjection` using the shared atlases, while deactivated Tab A releases its GPU vertex buffers.

### Atomic single-swap font zoom and config reload
- **Given:** Multiple active panes and background tabs with distinct glyphs.
- **When:** The user triggers font zoom or reloads `config.toml` with a valid or invalid terminal font change.
- **Then:** Valid changes prepare one replacement `SharedTerminalRenderResources`, swap atomically once, and mark active panes dirty; invalid changes retain the prior shared resources intact (`ADR 0059`).

### Shared Kitty image VRAM budget
- **Given:** Multiple panes displaying Kitty graphics images.
- **When:** Total uploaded GPU image texture bytes exceed `MAX_GPU_IMAGE_VRAM_BYTES` (`128 MiB`).
- **Then:** The window-shared LRU cache evicts oldest textures globally across panes so total Kitty image VRAM stays within `128 MiB`.

## Decisions

- **Choice:** Share `FontBook`, `Offscreen`, `GlyphAtlas`, `ColorAtlas`, `RenderPipeline`s, CPU staging, and `128 MiB` Kitty image LRU cache at window scope (`SharedTerminalRenderResources`) on the UI thread (`Rc`/`RefCell`).
- **Reason/source:** `DwriteState` uses `Rc`/`RefCell` on the UI thread; sharing per window eliminates N× duplication across panes without cross-thread locking overhead ([ADR 0125](../adr/0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md)).
- **Choice:** Dynamic power-of-two atlas growth (`GlyphAtlas` `512 → 1024 → 2048`, `ColorAtlas` `256/512 → 1024`).
- **Reason/source:** User selected Option B to minimize baseline memory for typical sessions while preserving existing maximum atlas capacities ([ADR 0125](../adr/0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md)).
- **Choice:** Active-tab-only GPU vertex state retention (lazy creation on activation, release on deactivation).
- **Reason/source:** User selected zero background GPU vertex buffer retention, relying on shared warm atlases for single-frame reconstruction upon tab switch ([ADR 0125](../adr/0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md)).

## Test Plan

- Unit and integration tests in `harbor-text` (shared `Offscreen` creation count, `GlyphAtlas` dynamic growth `512 → 1024 → 2048` and repack revisioning).
- Unit and WARP GPU tests (`$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`) covering `WidgetTextAtlas`, `ColorAtlas` dynamic growth, `SharedTerminalRenderResources` multi-pane rendering, shared Kitty image VRAM eviction, and atomic font swap.
- Frontend lifecycle tests in `harbor-app` / `harbor` verifying lazy GPU attach/detach on tab switches and zero GPU pipelines on inactive tabs.
- Manual Windows memory verification with 5–10 panes comparing `harbor.exe` `PrivateMemorySize64` before and after optimization.

## Out of Scope

- Server-side `NormalBuf` scrollback/history limits and eviction policy (`ADR 0073`, `ADR 0075`).
- Child OS process memory (`pwsh.exe`, `OpenConsole.exe`).
- Changing emoji fitting/clipping, Nerd Font overflow, or core terminal VT semantics (`ADR 0054`, `ADR 0093`, `ADR 0045`).
