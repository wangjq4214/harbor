# Config-Free Text/Widget Boundaries and Canonical Crate Types

**Status:** Active
**Date:** 2026-12-30
**Applies to:** `crates/harbor-text/Cargo.toml`, `crates/harbor-text/src/font.rs`, `crates/harbor-widget/src/text.rs`, `crates/harbor-widget/src/winit/host.rs`, `crates/harbor-app/Cargo.toml`, `crates/harbor-pty/src/lib.rs`, `crates/harbor-terminal/src/model.rs`
**Enforced by:** `cargo tree -p harbor-widget -i harbor-config`, `crates/harbor-text/src/font.rs`, `scripts/docs/check_examples.py`
**Revisit when:** `harbor-text` or `harbor-widget` adopts a shared external font-configuration crate or `harbor-app` directly hosts OS windows.
**Related:** [ADR 0045](./0045-gpu-independent-terminal-core-boundary.md), [ADR 0064](./0064-widget-and-application-component-ownership.md), [ADR 0140](./0140-harbor-widget-layered-external-api-design.md), [ADR 0142](./0142-independent-terminal-and-ui-font-fallback-chains.md).

## Context

`harbor-widget` is intended to be a domain-agnostic UI runtime ([ADR 0064](./0064-widget-and-application-component-ownership.md), [ADR 0140](./0140-harbor-widget-layered-external-api-design.md)), yet two dependency leaks had crept across crate boundaries:

1. `harbor-text` depended directly on `harbor-config` (`FontSettings`, `UiFontSettings`, `FONT_SIZE`, and `TEXT_PADDING` for an unused `TextMetrics::grid_dimensions` method), and `harbor-widget::winit::host::WinitWindowHost::reload_ui_fonts` accepted `&harbor_text::UiFontSettings` directly. That transitively pulled TOML parsing, path-layout helpers, and `harbor-config`'s `windows` dependencies into `harbor-widget` and forced consumers to match `harbor-text`'s schema types.
2. `harbor-app` enabled `harbor-widget/winit` in production dependencies solely because `harbor-app-ui` unit tests transitively relied on it via workspace feature unification, pulling `winit`, `windows`, and `arboard` into `harbor-app`.
3. `TerminalSize { rows, cols }` was duplicated identically in `harbor-pty` and `harbor-terminal` even though `harbor-terminal` already depends on `harbor-pty`.

Alternatives considered:

- **Re-exporting `harbor_config::UiFontSettings` through `harbor-widget`:** rejected because it preserves the transitive `harbor-config` / `toml` dependency in `harbor-widget` instead of decoupling the text core.
- **Keeping `harbor-widget/winit` enabled on `harbor-app`:** rejected because `harbor-app` owns application models and state reducers, not native OS window hosting; test-only `winit` usage belongs in `[dev-dependencies]` of the test-owning crate.

## Decision

1. **Config-free `harbor-text` and `harbor-widget`:**
   - `harbor-text` defines backend-neutral `FontSpec { family, size, fallback }` alongside `DEFAULT_FONT_SIZE` (`16.0`) and `DEFAULT_UI_FONT_SIZE` (`14.0`), and carries zero dependency on `harbor-config`.
   - `harbor-widget::text` re-exports `FontBook` and `FontSpec`; `WinitWindowHost::reload_ui_fonts` takes `&harbor_widget::text::FontSpec`.
   - Mapping from `harbor_config::{FontSettings, UiFontSettings}` to `FontSpec` happens at the application/terminal adapters (`harbor_terminal::render::load_system_fonts` and `src/shell.rs`).
2. **Host-free `harbor-app` production boundary:**
   - `harbor-app` depends on `harbor-widget` without the `winit` feature; crates whose tests exercise `harbor_widget::winit` (such as `harbor-app-ui`) declare `harbor-widget = { workspace = true, features = ["winit"] }` explicitly under `[dev-dependencies]`.
3. **Single canonical `TerminalSize`:**
   - `harbor_pty::TerminalSize` (including `const fn normalized(self)`) is the sole `TerminalSize` definition, re-exported at the root of `harbor-terminal` without struct duplication.

## Consequences

- `harbor-widget` and `harbor-text` have zero direct or transitive dependency on `harbor-config`, `toml`, or `toml_edit`.
- `harbor-app` compiles and tests without `winit` or `arboard` in its production dependency graph.
- Embedders and `harbor-server` pass `TerminalSize` seamlessly across `harbor-pty` and `harbor-terminal` without manual conversions.
