# `harbor-terminal` API Ergonomics and Surface Cleanup

**Spec ID:** 0083
**Status:** Draft
**Date:** 2026-12-24
**Sources:** conversation refinement decisions (2026-12-24), [ADR 0141](../adr/0141-harbor-terminal-layered-external-api-design.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)

## Requirements

1. **Builder entry point and constructor consolidation:**
   - Add `TerminalBuilder` and `Terminal::builder(size: TerminalSize) -> TerminalBuilder`, re-exported at both the `harbor_terminal` crate root and `harbor_terminal::prelude`.
   - `TerminalBuilder` supports fluent configuration for `.appearance(TerminalAppearance)`, `.history(HistoryLimits)`, `.clipboard_delivery(ClipboardDelivery)`, `.backdrop_available(bool)`, and `.host_driven_resize(bool)`, finalizing via `.build() -> Terminal` (delegating to `Terminal::with_options(size.rows, size.cols, options)`).
   - Retain `Terminal::with_options(rows, cols, options)`, `Terminal::new_headless(rows, cols)` (minimal zero-boilerplate entry for tests and quick starts), and `Terminal::new_headless_with_io(...)` (for test and custom stream adapters).
   - Remove `Terminal::new_headless_with_appearance` and `Terminal::new_headless_with_history` directly (pre-1.0 cleanup) and migrate all workspace callers—including `crates/harbor-server/src/workspace/session.rs` (replacing the multi-step `new_headless_with_history` + `set_backdrop_available` + `set_clipboard_delivery` sequence), examples, and tests—to `Terminal::builder(...)` or `Terminal::with_options(...)`.

2. **Single-session configuration hot reload:**
   - Preserve and verify `Terminal::apply_configuration(&mut self, palette: Palette, history: HistoryLimits) -> anyhow::Result<()>` (already implemented in `crates/harbor-terminal/src/configuration.rs` and used by `crates/harbor-server/src/workspace/commands.rs`), enabling single-session hosts to update palette and history limits without going through multi-session `prepare_configuration_with_history` + `tx.commit(...)`.

3. **Scrolling and appearance method-surface cleanup:**
   - Remove `Terminal::appearance_rgba()` and the redundant `Terminal::appearance` field (zero production callers; eliminates confusion between construction-time tint and active session palette). `Terminal::clear_rgba(backdrop_available)` and `TerminalUpdate` / `TerminalProjection::appearance` are the sole current-color accessors.
   - Narrow `Terminal::scroll_viewport_up`, `scroll_viewport_down`, `scroll_viewport_to_top`, and `scroll_viewport_to_bottom` to `#[cfg(test)] pub(crate)` (zero production callers).
   - Standardize public viewport scrolling on `TerminalEventOutcome`-returning `command_*` methods, adding:
     - `Terminal::command_scroll_up(&mut self, lines: usize) -> TerminalEventOutcome`
     - `Terminal::command_scroll_down(&mut self, lines: usize) -> TerminalEventOutcome`
     alongside existing `command_page_up`, `command_page_down`, `command_scroll_to_top`, and `command_scroll_to_bottom`. All six share the same `command_scroll` pipeline (PTY drain, alternate-screen no-op guard, pointer key-press/scroll-snap handling, and `outcome.redraw` reporting).

4. **Remove Harbor-specific `project_recognition` leakage from `harbor-terminal`:**
   - Remove `Terminal::project_recognition`, `Terminal::project_snapshot()`, `TerminalOutputEvent::Project`, `parser::osc::Action::Project`, and the hardcoded `b"harbor;"` prefix match in `crates/harbor-terminal/src/parser/osc.rs`.
   - Add a host-neutral, bounded `TerminalOutputEvent::Osc777Extension(Vec<u8>)` (bounded at 4096 bytes) emitted for non-empty `OSC 777` payloads that do not start with `b"notify;"`. Malformed `notify;` payloads and oversized (`> 4096` bytes) payloads remain consume-ignored.
   - Move `harbor_config::project::ProjectRecognition` ownership into `harbor-server`'s `ServerSession`: feed `ProjectEvent::parse(&payload)` on `TerminalOutputEvent::Osc777Extension(payload)` when `payload.starts_with(b"harbor;")`, reset it on `TerminalOutputEvent::ShellIntegrationReset` (so `RIS` `\x1bc` clears it while `Terminal::hard_reset()` keeps it intact), and read `session.project_recognition.snapshot()` in `crates/harbor-server/src/workspace/commands.rs`.
   - Migrate `crates/harbor-terminal/tests/project_metadata.rs` to `harbor-server` (verifying `ProjectRecognition` over `TerminalOutputEvent::Osc777Extension`), and replace `harbor-terminal` parser/lifecycle assertions with host-neutral `OSC 777` extension tests (e.g., `777;vendor;...`).

5. **Bilingual documentation sync:**
   - Update `docs/terminal/README.md`, `docs/zh-CN/terminal/README.md`, `docs/terminal/embedding.md`, and `docs/zh-CN/terminal/embedding.md` per [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md) to showcase `Terminal::builder(TerminalSize)`, remove references to `appearance_rgba`, `new_headless_with_appearance`, `new_headless_with_history`, `project_snapshot`, and `TerminalOutputEvent::Project`, and document both the unified `command_*` scrolling API and `TerminalOutputEvent::Osc777Extension`.

## Solution

- **Builder wrapper (`crates/harbor-terminal/src/lib.rs`):** Add `TerminalBuilder` holding `size: TerminalSize` and `options: TerminalOptions`, forwarding each setter to `TerminalOptions` and finishing with `Terminal::with_options(self.size.rows, self.size.cols, self.options)`. Re-export `TerminalBuilder` at crate root and `prelude`. Delete `new_headless_with_appearance` and `new_headless_with_history`.
- **Caller migration:** Replace `new_headless_with_history` + post-construction `set_backdrop_available` / `set_clipboard_delivery` in `crates/harbor-server/src/workspace/session.rs` with `Terminal::builder(TerminalSize { rows: size.rows, cols: size.cols })...build()`, and migrate all remaining examples and tests from the two removed constructors to `Terminal::builder(...)` or `Terminal::with_options(...)`.
- **Remove stale tint state (`crates/harbor-terminal/src/lib.rs`):** Delete `Terminal::appearance_rgba()` and the `Terminal::appearance` struct field (which is only read by `appearance_rgba()`). Update unit tests that asserted `appearance_rgba()` (e.g., `crates/harbor-terminal/src/lib.rs` and `crates/harbor-terminal/src/update/tests.rs`) to verify `clear_rgba(...)` and `read_update(now).appearance`.
- **Consolidate scroll API (`crates/harbor-terminal/src/lib.rs`):** Mark `scroll_viewport_{up,down,to_top,to_bottom}` as `#[cfg(test)] pub(crate)` and add `command_scroll_up(&mut self, lines: usize) -> TerminalEventOutcome` and `command_scroll_down(&mut self, lines: usize) -> TerminalEventOutcome` delegating to `self.command_scroll(...)`.
- **Host-neutral `OSC 777` extension (`crates/harbor-terminal/src/parser/osc.rs`, `handlers.rs`, `types.rs`, `lib.rs` → `crates/harbor-server`):** Replace `Action::Project` / `TerminalOutputEvent::Project` and `Terminal::project_recognition` with bounded `TerminalOutputEvent::Osc777Extension(Vec<u8>)` (max 4096 bytes) for non-empty non-`notify;` `OSC 777` payloads. Move `ProjectRecognition` into `harbor-server::ServerSession`, handling `b"harbor;"` payloads in `session.rs`, resetting on `ShellIntegrationReset`, and reading `session.project_recognition.snapshot()` in `commands.rs`.
- **Docs:** Keep English and Simplified Chinese terminal README and embedding guides aligned with the updated public surface and runnable examples.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Construction seam | Embedder / `harbor-server` → `TerminalBuilder` / `TerminalOptions` → `Terminal` | `TerminalSize` plus optional appearance, history, clipboard delivery, backdrop availability, and host-driven resize policy | Configured headless `Terminal` with all startup policies installed before `start_session_from_endpoints` parses any PTY bytes |
| Single-session reload seam | Single-session host / `harbor-server` → `Terminal::apply_configuration` | Valid `Palette` and `HistoryLimits` | Same-size palette and history update without caller-managed `ConfigurationResize` transaction ceremony |
| Viewport scroll seam | Embedder / `harbor-server` → `Terminal::command_*` | Scroll action (`up(lines)`, `down(lines)`, `page_up`, `page_down`, `to_top`, `to_bottom`) | PTY drain, alternate-screen no-op guard, selection/scroll-snap handling, and `TerminalEventOutcome` with accurate `redraw` flag |
| Color/appearance seam | Embedder / renderer → `Terminal::clear_rgba` & `TerminalProjection::appearance` | `backdrop_available: bool` (or frame update read) | Current active session palette colors without a stale startup-tint getter |
| Host extension seam | `harbor-terminal` parser → `TerminalOutputEvent::Osc777Extension(Vec<u8>)` → `harbor-server::ServerSession` `ProjectRecognition` | Non-empty, non-`notify;` `OSC 777` payload bounded to 4096 bytes | Host-neutral raw payload delivery in `harbor-terminal` and isolated `ProjectRecognition` state tracking (with `ShellIntegrationReset` clearing on `RIS`) in `harbor-server` |

## End-to-End Tests

### Order-independent construction preserves startup policies before PTY output
- **Given:** Custom `TerminalAppearance`, `HistoryLimits`, `ClipboardDelivery::Discard`, `backdrop_available = true`, and `host_driven_resize = true`.
- **When:** Constructing a terminal via `Terminal::builder(size).appearance(...).history(...).clipboard_delivery(...).backdrop_available(true).host_driven_resize(true).build()` and attaching a session with `start_session_from_endpoints`.
- **Then:** All policies take effect before the first PTY byte is parsed (e.g., OSC 52 writes are discarded, backdrop flag and history limits match, and ordinary resizes remain host-driven).

### Single-session `apply_configuration` updates palette and history without `ConfigurationResize`
- **Given:** An active single-session `Terminal` with initial palette and history limits.
- **When:** Calling `terminal.apply_configuration(new_palette, new_history)`.
- **Then:** Returns `Ok(())`, subsequent `clear_rgba(...)` and `read_update(now).appearance` reflect `new_palette`, and retained history enforces `new_history` without requiring `prepare_configuration_with_history` / `commit`.

### Unified `command_*` scrolling handles drain, alt screen, selection, and `redraw`
- **Given:** A `Terminal` with primary scrollback history (and separately an alternate-screen session) and an active selection / scroll-snap suppression state.
- **When:** Invoking `command_scroll_up(n)`, `command_scroll_down(n)`, `command_page_up()`, `command_page_down()`, `command_scroll_to_top()`, and `command_scroll_to_bottom()`.
- **Then:** Primary-screen calls drain pending PTY output, trigger pointer key-press/scroll-snap handling, and return `TerminalEventOutcome` with `redraw == true` only when `view_offset` changed; alternate-screen calls are safe no-ops returning `TerminalEventOutcome::default()`.

### Color accessors always reflect active palette with no stale startup-tint API
- **Given:** A `Terminal` constructed with a startup palette and later updated via `apply_configuration` (or session OSC palette change).
- **When:** Querying `clear_rgba(backdrop_available)` and `read_update(now).appearance`.
- **Then:** Both reflect the current active palette rather than the construction-time palette, and `appearance_rgba` is no longer present in the public API.

### Host-neutral `OSC 777` extension delivery and `harbor-server`-owned `ProjectRecognition`
- **Given:** A `harbor-terminal` parser receiving `OSC 777;vendor;hello`, `OSC 777;notify;invalid`, an oversized (`> 4096` bytes) `OSC 777` payload, and `OSC 777;harbor;1;...` sequences, plus a `harbor-server` `ServerSession` consuming drained `TerminalOutputEvent`s.
- **When:** Draining events from `harbor-terminal`, feeding `Osc777Extension` events into `ServerSession`, triggering `Terminal::hard_reset()`, and separately sending `RIS` (`\x1bc`).
- **Then:** `harbor-terminal` emits `TerminalOutputEvent::Osc777Extension` for `vendor;hello` and `harbor;1;...` without referencing `harbor_config::project::*`, consume-ignores malformed `notify;` and `> 4096`-byte payloads; `ServerSession` updates `project_recognition` on `b"harbor;"` payloads, retains it across `Terminal::hard_reset()`, and clears it on `RIS` (`ShellIntegrationReset`).

## Decisions

- **Choice:** Add `Terminal::builder(TerminalSize)...build()` and remove `new_headless_with_appearance` / `new_headless_with_history` directly while keeping `new_headless` and `new_headless_with_io`.
- **Reason/source:** Settled in conversation (2026-12-24) and recorded in [ADR 0141](../adr/0141-harbor-terminal-layered-external-api-design.md). Pre-1.0 cleanup eliminates stacked constructors and post-construction ordering traps without keeping redundant deprecated aliases.

- **Choice:** Remove `Terminal::appearance_rgba()` (and the redundant `Terminal::appearance` field) and narrow `scroll_viewport_*` to `#[cfg(test)] pub(crate)`, standardizing public scrolling on `command_*` (adding `command_scroll_up(lines)` and `command_scroll_down(lines)`).
- **Reason/source:** Settled in conversation (2026-12-24) and recorded in [ADR 0141](../adr/0141-harbor-terminal-layered-external-api-design.md). Workspace scans showed zero production callers for both `appearance_rgba()` and `scroll_viewport_*`; unifying on `command_*` prevents callers from accidentally skipping PTY drain, alt-screen guards, or `TerminalEventOutcome` handling.

- **Choice:** Decouple Harbor-specific `project_recognition` from `harbor-terminal` in this round by replacing it with a bounded, host-neutral `TerminalOutputEvent::Osc777Extension(Vec<u8>)` (4096-byte limit) and moving `ProjectRecognition` ownership into `harbor-server::ServerSession`.
- **Reason/source:** Explicitly requested by user (2026-12-24) and recorded in [ADR 0141 Section 4](../adr/0141-harbor-terminal-layered-external-api-design.md) so `harbor-terminal` carries no Harbor business-domain types or hardcoded `"harbor;"` wire prefixes.

## Test Plan

- `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (formatting, docs, layout, and lockfile checks).
- `python scripts/docs/check_examples.py --include-readmes` (public API and README example verification).
- `cargo test --locked -p harbor-terminal --no-default-features` (verifies `--no-default-features` headless boundary per [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)).
- `cargo test --locked -p harbor-terminal -p harbor-server` (engine, builder, scrolling, configuration reload, host-neutral `OSC 777` extension, and `harbor-server` `ProjectRecognition` lifecycle tests).

## Out of Scope

- Removing or replacing `Terminal::new_headless_with_io` (retained for test harnesses and custom stream adapters).
- Changing multi-session atomic resize/configuration transaction APIs in `harbor_terminal::host`.
