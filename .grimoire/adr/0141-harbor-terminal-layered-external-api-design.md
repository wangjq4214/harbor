# Layered External API Design for `harbor-terminal`

**Status:** Active
**Date:** 2026-12-24
**Applies to:** `crates/harbor-terminal/src/lib.rs`, `crates/harbor-terminal/src/terminal.rs`, `crates/harbor-terminal/src/terminal/`, `crates/harbor-terminal/src/render.rs`, `crates/harbor-server/src/workspace/session.rs`
**Enforced by:** `crates/harbor-terminal/tests/boundary_contract.rs`, `scripts/docs/check_examples.py`
**Revisit when:** harbor-terminal reaches 1.0 semver stability or changes its 4-layer embedder module layout.
**Amended:** 2026-12-24 (Refined builder entry point, removed legacy constructors, cleaned up `appearance_rgba` and `scroll_viewport_*`, and removed Harbor-specific `project_recognition` leakage from `harbor-terminal`)
**Note (2026-12-30):** Factual boundary refinements: `Terminal::terminal_size_for` is always compiled without requiring `render-pipeline`, `bytemuck` is gated behind `render-pipeline`, `render::load_system_fonts` adapts `harbor_config::FontSettings` to `harbor_text::FontSpec` ([ADR 0152](./0152-config-free-text-and-widget-crate-boundaries.md)), and `ProjectRecognition`/`ProjectEvent` moved from `harbor-config` into `crates/harbor-server/src/project_recognition.rs`. `Terminal`, `TerminalOptions`, and `TerminalBuilder` implementations moved from `crates/harbor-terminal/src/lib.rs` into `crates/harbor-terminal/src/terminal.rs` and `crates/harbor-terminal/src/terminal/{options,session,input,projection,commands}.rs`, keeping `lib.rs` as the thin 4-layer facade with identical public exports.

## Context

`harbor-terminal` is designed as a standalone, `harbor-widget`-independent terminal engine with an optional `wgpu` renderer (see [ADR 0045](0045-gpu-independent-terminal-core-boundary.md) and `docs/terminal/embedding.md`). While its internal boundaries (streaming parser, screen/history model, selection/pointer state, session I/O adapter, and GPU pipeline) are sound, its public API surface has grown overly flat and wide, increasing cognitive cost for embedders who do not use `harbor-widget`:

1. **Flat root export surface with leaked internals:** `crates/harbor-terminal/src/lib.rs` exposes 7 `pub mod` items and 102 flat `pub use` re-exports—38 of which have zero callers in other workspace crates—mixing core engine types with internal render layers, internal state machines (`NormalBuf`, `PointerInteraction`, `selection_model`), and unrelated upstream re-exports (`AtlasGlyph`, `load_system_ui_fonts`).
2. **Over-exposed `render` module and duplicate paths:** `crates/harbor-terminal/src/render.rs` exposes 11 `pub mod` items for internal pipeline layers, and geometry/timing modules appear under duplicate public paths (`cursor_blink` and `layout` both at the root and inside `render`).
3. **Wide `Terminal` method surface and multi-step setup:** `Terminal` carries 95 `pub fn` items, including 4 stacked `new_headless*` constructors followed by ordering-sensitive post-construction setters (`set_clipboard_delivery`, `set_backdrop_available`, `use_host_resize_scheduling`), and lacks a simple `apply_configuration` helper for single-session same-size palette/history reloads.
4. **Multi-session host APIs mixed into the crate root:** Asynchronous resize scheduling and multi-terminal atomic configuration transaction APIs sit alongside day-one headless entry points, even though only multi-tab independent hosts need them.

## Decision

Adopt a progressive, 4-layer pre-1.0 external API contract for `harbor-terminal` tailored to standalone, non-widget embedders (headless consumers, custom `winit`/`egui`/`iced`/native hosts, and multi-session hosts):

### 1. Progressive 4-Layer External API

- **Layer 0 — Minimal Root & `prelude`:**
  - **Crate root:** `Terminal`, `TerminalBuilder`, `TerminalOptions`, `TerminalSize`, `TerminalAppearance`, `TerminalUpdate`, `TerminalProjection`, `TerminalSnapshot`, `UpdateDamage`, `FrameDemand`.
  - **`prelude`:** concise everyday non-widget embedding imports:
    - `Terminal`, `TerminalBuilder`, `TerminalOptions`, `TerminalSize`, `TerminalAppearance`, `FrameDemand`, `TerminalUpdate`
    - `input::{TerminalEvent, TerminalEventOutcome, TerminalKey, TerminalKeyboardEvent, TerminalModifiers, TerminalPointerEvent, TerminalPointerPhase, TerminalPointerButton, TerminalFocusEvent, Preedit}`
    - `events::TerminalOutputEvent`
    - Under `#[cfg(feature = "render-pipeline")]`: `render::{RenderTarget, RenderViewport, TerminalGpuAccess, TerminalRenderPipeline}`

- **Layer 1 — Domain Modules (always compiled under `--no-default-features`):**
  - **`input`:** `TerminalEvent`, `TerminalEventOutcome`, `TerminalKeyboardEvent`, `TerminalKey`, `TerminalKeyLocation`, `TerminalKeyMetadata`, `TerminalModifiers`, `TerminalPointerEvent`, `TerminalPointerPhase`, `TerminalPointerButton`, `TerminalFocusEvent`, `Preedit`, `InputModes`, `MouseTrackingMode`, `MouseEncoding`, `PasteDisposition`, `should_confirm_multiline`.
  - **`events`:** `TerminalOutputEvent`, `CommandStatus`, `ProgressState`, `ProgramStatus`, `ProgramStatusKind`, `ShellIntegrationMarker`, `WorkingDirectoryMetadata`, `TerminalNotification`, `ClipboardWrite`, `ClipboardDelivery`, `Osc7577Event`.
  - **`snapshot`:** `TerminalSnapshot`, `SnapshotCells`, `Cell`, `CellAttrs`, `CellExtra`, `DirtyRange`, `HyperlinkId`, `SelectionBounds`, `CursorShape`, `UnderlineStyle`, `TextUnitOverflow`, `Color`, `Palette`, `HistoryLimits`.
  - **`read_model`:** bounded retained-content read API (existing contract).
  - **`search`:** canonical facade over `literal_search` (`literal_search` remains publicly available for compatibility).
  - **`graphics`:** decoded image and placement descriptors (`DecodedImage`, `ImagePlacementDescriptor`, `PlacementZBand`, plus existing protocol sub-exports).

- **Layer 2 — `render` Host Facade (geometry/text always available; GPU pipeline gated by `render-pipeline`):**
  - **Always compiled (`--no-default-features` compatible):** `RenderTarget`, `RenderViewport`, `CursorBlinkState`, `ime_anchor_position`, `PreeditGlyph`, `PreeditLayout`, `layout_preedit`, `FontBook`, `TextMetrics`, `load_system_fonts`.
  - **Gated by `#[cfg(feature = "render-pipeline")]`:** `TerminalRenderPipeline`, `SharedTerminalRenderResources`, `PreparedFontSwap`, `TerminalGpuAccess`, `alpha_mode_supports_transparency`, and `render::layers` (`Background`, `Cursor`, `Decoration`, `ImageLayer`, `Scrollbar`, `Selection`, `Text`, `UploadMode`, `UploadPlan`, `UploadPolicy`, `MAX_GPU_IMAGE_VRAM_BYTES`) so standalone layer types remain supported per `docs/terminal/embedding.md` without polluting the crate root or `render`'s top level.
  - The 11 internal submodules of `render.rs` become `pub(crate) mod`.
  - Duplicate root modules `cursor_blink` and `layout` are removed so `render` is the single canonical home.

- **Layer 3 — Multi-Session `host` & Low-Level `ext`:**
  - **`host`:** multi-tab/multi-session resize scheduling and atomic configuration transaction APIs (`ResizeStatus`, `ResizeOutcome`, `ConfigurationResize`, `ConfigurationBarrier`, `ResizeGroupError`, `resize_configuration_group`, `resize_configuration_group_with_check`).
  - **`ext`:** low-level engine and link helpers (`Screen`, `TerminalParser`, `AltScreenAction`, `CharacterProtection`, `CursorStyleArg`, `ImplicitUrlMatch`, `implicit_url_at`, `osc8_hyperlink_at`, `visible_cell_at_position`, `safe_preview_line`, `KITTY_KEYBOARD_FLAG_*`, `IMPLEMENTED_KITTY_KEYBOARD_FLAGS`, `KITTY_KEYBOARD_FLAGS_MASK`).

### 2. Internalized Implementation Details

The following items are narrowed to `pub(crate)` or removed from the public root surface because external code should not manipulate internal invariants directly or rely on unrelated upstream re-exports:

- `NormalBuf`
- `PointerInteraction`
- `selection_model` (`SelectionModel`, `SelectionRange`, `SelectionGranularity`, `SelectionOutcome`, `AutoScroll`, `GenPos`)
- Unrelated `harbor_text` root re-exports (`AtlasGlyph`, `load_system_ui_fonts`)

### 3. Ergonomic Engine Entry Points

- **`Terminal::builder(TerminalSize)` & constructor consolidation:** Introduce `TerminalBuilder` (`Terminal::builder(size).appearance(...).history(...).clipboard_delivery(...).backdrop_available(...).host_driven_resize(...).build()`) delegating to `Terminal::with_options(rows, cols, options)` so embedders can configure all startup policy in one order-independent expression before PTY attachment and parsing. Keep `Terminal::with_options(rows, cols, options)`, `Terminal::new_headless(rows, cols)`, and `Terminal::new_headless_with_io(...)`. Remove `Terminal::new_headless_with_appearance` and `Terminal::new_headless_with_history` directly (pre-1.0 cleanup) and migrate all workspace callers (including `crates/harbor-server/src/workspace/session.rs`, examples, and tests).
- **`Terminal::apply_configuration`:** Implemented and adopted by `harbor-server`; remains the single-session same-size palette and history-limit reload entry point, avoiding the multi-session `ConfigurationResize` ceremony when atomic cross-terminal rollback is not needed.
- **Method surface cleanup (`appearance_rgba`, `scroll_viewport_*` vs `command_*`):**
  - Remove `Terminal::appearance_rgba()` and the unused `Terminal::appearance` field (zero production callers; eliminates the "construction-time tint vs active palette" trap). `Terminal::clear_rgba(backdrop_available)` and `read_update(now).appearance` remain the sole current-color APIs.
  - Narrow `scroll_viewport_{up,down,to_top,to_bottom}` to `#[cfg(test)] pub(crate)` (zero production callers). Unify public viewport scrolling under `command_*` returning `TerminalEventOutcome` (`command_page_up`, `command_page_down`, `command_scroll_to_top`, `command_scroll_to_bottom`, plus `command_scroll_up(lines)` and `command_scroll_down(lines)`).

### 4. Host-Neutral Extension Boundary (Remove Harbor-Specific `project_recognition`)

- Remove `project_recognition: harbor_config::project::ProjectRecognition`, `Terminal::project_snapshot(&self) -> Option<harbor_config::ProjectRecipe>`, `TerminalOutputEvent::Project(harbor_config::project::ProjectEvent)`, and the hardcoded `b"777" if payload.starts_with(b"harbor;")` parser branch from `harbor-terminal`.
- Replace them with a generic, host-neutral, bounded `TerminalOutputEvent::Osc777Extension(Vec<u8>)` (bounded at 4096 bytes) emitted for non-empty `OSC 777` payloads that do not start with `b"notify;"` (malformed `notify;` payloads and oversized payloads remain consume-ignored).
- Move `ProjectRecognition` ownership into `harbor-server`'s `ServerSession`, where `session.rs` applies `crate::project_recognition::ProjectEvent::parse(&payload)` on `TerminalOutputEvent::Osc777Extension(payload)` when `payload.starts_with(b"harbor;")` and resets it on `TerminalOutputEvent::ShellIntegrationReset` (preserving existing `RIS` reset vs `hard_reset` retention semantics).

## Consequences

- Standalone non-widget embedders can start with `harbor_terminal::prelude::*` or the minimal root surface and progressively opt into `input`, `events`, `snapshot`, `render`, `host`, and `ext` as their host complexity grows.
- Headless `--no-default-features` consumers gain clean access to `render::{RenderTarget, RenderViewport, CursorBlinkState, TextMetrics, FontBook, load_system_fonts}` without pulling in `wgpu` or `pollster`, preserving ADR 0045.
- Internal render layers and internal state machines no longer leak at the crate root, while `render::layers` and `host` preserve documented standalone-layer and multi-session contracts.
- `harbor-terminal` no longer depends on Harbor-specific `harbor_config::project::*` business types or hardcoded `"harbor;"` wire prefixes, while external embedders gain a bounded host-neutral `OSC 777` extension hook.
- Downstream crates (`harbor-ipc`, `harbor-server`, `harbor-app`, `harbor-app-ui`, and root `src/`) import from single canonical module paths and use `Terminal::apply_configuration` for simple reloads.
