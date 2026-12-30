# DPI-Aware Terminal Font and Geometry Scaling

**Status:** Active
**Date:** 2026-12-30
**Applies to:** `crates/harbor-config/src/theme_defaults.rs`, `crates/harbor-terminal/src/render/layout.rs`, `crates/harbor-terminal/src/scrollbar_geometry.rs`, `crates/harbor-terminal/src/render/scrollbar.rs`, `src/remote_session/pane_registry.rs`, `src/remote_session/font_state.rs`, `src/remote_session/topology_sync.rs`, `src/remote_session.rs`, `src/shell.rs`
**Enforced by:** `src/remote_session/pane_registry/tests.rs`, `crates/harbor-terminal/src/render/layout.rs`, `crates/harbor-terminal/src/render/scrollbar.rs`, `crates/harbor-app/src/terminal_view/tests.rs`
**Revisit when:** Per-monitor independent font overrides, subpixel fractional cell snapping changes, or explicit IPC-carried padding/scrollbar geometry fields are introduced.
**Note (2026-12-30):** `TerminalFontState` and DPI font scaling moved into `src/remote_session/font_state.rs`, `sync_pane_allocations` moved into `src/remote_session/topology_sync.rs`, and unit/GPU DPI tests moved into `src/remote_session/pane_registry/tests.rs`.

## Context

Under [ADR 0142](./0142-independent-terminal-and-ui-font-fallback-chains.md), `[font.ui].size` used logical dp scaled by the window `scale_factor`, whereas terminal `[font].size` (default `24.0`) was passed directly to DirectWrite as physical pixels. `WindowEvent::ScaleFactorChanged` updated UI chrome scaling and invalidated terminal sequence caches (`sync_raster_scale`), while leaving `TerminalFontState`, `TextMetrics`, `TEXT_PADDING`, and scrollbar geometry unscaled. Moving Harbor between monitors with different DPI (e.g. `100% <-> 150% <-> 200%`) caused terminal text to shrink/enlarge relative to UI chrome and shifted pane grid dimensions (`rows`/`cols`).

Alternatives considered:

- **Keeping `[font].size` as physical pixels and scaling only on `ScaleFactorChanged` relative to the startup monitor:** rejected because startup appearance and `config.toml` values would still depend on whichever monitor the window opened on, unlike `[font.ui].size`.
- **Automatically migrating existing `config.toml` `[font].size` values:** rejected to preserve Harbor's non-mutating configuration policy ([ADR 0113](./0113-diagnostics-crash-reporting-and-release-readiness.md)); keeping `6..=144` validation unchanged preserves compatibility while setting the default `FONT_SIZE` to `16.0` dp (`24.0` px at 150% DPI).
- **Adding scaled padding/scrollbar fields to `PaneGeometryDto`:** rejected as unnecessary because `PaneGeometryDto` already carries `scale_factor` and physical `TextMetrics`, allowing both client and server (`set_pane_geometries`) to derive identical scaled `TEXT_PADDING` via `RenderViewport::from_target` without an IPC protocol bump.

## Decision

- **`[font].size` in logical dp with `16.0` default:**
  - `[font].size` (validation range `6.0..=144.0`) represents logical dp, matching `[font.ui].size`; `FONT_SIZE` defaults to `16.0` dp (`24.0` px at 150% scaling). Existing `config.toml` files are never auto-rewritten.
  - Runtime zoom (`Ctrl+` / `Ctrl-` / `Ctrl+0`) operates in logical dp with a `1.0` dp step (`FONT_ZOOM_STEP = 1.0`), clamped to `[FONT_SIZE_MIN, FONT_SIZE_MAX]`, and preserves the active logical zoom across DPI transitions.
- **Startup and `ScaleFactorChanged` atomic font swap:**
  - `TerminalFontState` tracks logical `configured` / `effective` / `runtime_size` separately from `scale_factor` and `effective_physical_size`.
  - DirectWrite rasterizes terminal glyphs at `(logical_size * scale_factor).min(512.0)` (preserving non-positive/non-finite rejection on invalid config values and capping extreme sizes within `GlyphAtlas::MAX_ATLAS_SIZE`).
  - `RemotePaneRegistry::new` initializes with the window's initial `scale_factor`; `Shell::handle_window_event` (after `main_host.handle_window_event` updates `Viewport.scale_factor`) and `RemotePaneRegistry::sync_pane_allocations` invoke `sync_scale_factor`, atomically rebuilding `FontBook`, `TextMetrics`, scalar atlas, and sequence caches via `SharedTerminalRenderResources::prepare_font_swap` / `commit_font_swap` without restarting shells or losing scrollback ([ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md)).
  - Invalid `scale_factor` (`<= 0.0`, non-finite) and failed font swaps leave prior `scale_factor` and shared GPU resources intact.
- **DPI-scaled terminal viewport padding and scrollbar geometry:**
  - `RenderViewport` carries `scale_factor` (with `effective_scale_factor()` defaulting non-positive/non-finite values to `1.0`); `RenderViewport::from_target` scales `TEXT_PADDING` by `scale_factor` for layout, grid `rows`/`cols`, IME anchor, pointer hit-testing, box drawing, decorations, and sticky prompt header on both client and server.
  - `ScrollbarGeometry` and `Scrollbar` scale `SCROLLBAR_WIDTH`, `SCROLLBAR_MARGIN`, `SCROLLBAR_MIN_THUMB_HEIGHT`, `SCROLLBAR_MARK_HEIGHT`, `SCROLLBAR_MARK_HIT_HALF_HEIGHT`, and `SCROLLBAR_BORDER_RADIUS` by `effective_scale_factor()`, and `ScrollbarUploadKey` tracks `scale_factor_bits`.

## Consequences

- Moving Harbor between displays of different DPI maintains consistent visual font size, margins, scrollbar proportions, and `rows`/`cols` grid dimensions alongside `[font.ui]` chrome.
- Users upgrading from older builds with an explicit `[font].size` in `config.toml` (e.g. `24.0`) will see logical-dp sizing at their monitor's DPI and can adjust `size` manually if desired.
- Future terminal layout constants added to `RenderViewport` or scrollbar hit-testing must explicitly account for `scale_factor` rather than assuming `1.0` dp = `1.0` px.
