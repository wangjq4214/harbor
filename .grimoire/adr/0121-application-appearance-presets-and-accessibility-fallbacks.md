# Application Appearance Presets and Accessibility Fallbacks

**Status:** Active
**Date:** 2026-12-18
**Applies to:** `crates/harbor-config/src/`, `crates/harbor-app-ui/src/appearance.rs`, `src/chrome.rs`
**Enforced by:** `crates/harbor-app-ui/src/workspace/tests/theme_surfaces.rs`, `crates/harbor-widget/tests/appearance_validation.rs`
**Revisit when:** Command Palette appearance commands persist to config.toml or Windows accessibility tracking changes.
**Related:** [ADR 0026](./0026-unified-window-backdrop-tint-chain.md), [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md), [ADR 0070](./0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md)

## Context

[ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md) established that terminal palettes govern terminal content only while application appearance is a separate day/night boundary, intentionally leaving defaults, system following, switching UI, and persistence unspecified. Issue #247 (N13) requires a unified product theme system across application chrome and overlays, built-in presets with live TOML and Command Palette switching, and opaque/high-contrast and reduced-transparency/reduced-motion fallbacks while keeping terminal glyphs and confirmation dialogs sharp and readable.

Three design questions required durable resolution:

1. **Preset scope vs. terminal-theme coupling:** Adding a terminal color-scheme catalog into application appearance would blur [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md)'s boundary and expand configuration, IPC, and documentation scope beyond chrome appearance.
2. **Command Palette persistence:** Silently rewriting `config.toml` when switching appearance from the Command Palette would introduce disk-write conflict, read-only/portable-mode, and rollback risks, contrary to Harbor's explicit-save discipline.
3. **Accessibility fallback triggers:** Relying solely on manual configuration would miss Windows accessibility behavior, whereas coupling Windows preference observation with explicit overrides preserves both native OS responsiveness and deterministic verification.

## Decision

- **Application-only built-in presets (preserving [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md)):** Support four built-in application appearance modes under `[appearance]` in `config.toml`: `system` (default, follows Windows light/dark app mode), `dark` (Glacier dark glass), `light` (day-mode glass), and `high-contrast` (opaque high-contrast chrome). Terminal palettes remain exclusively under `[colors]`; N13 neither introduces built-in terminal color-scheme catalogs nor couples terminal colors to chrome tokens.
- **Code-level material recipes and non-persisting Command Palette override (preserving [ADR 0070](./0070-shared-application-glass-presets-with-local-overrides.md)):** `[appearance]` exposes only preset selection and accessibility fallback overrides (`reduced_transparency`, `reduced_motion`), never raw blur, refraction, or rim shader parameters. Command Palette appearance switching applies a live in-memory session override in the running client without writing `config.toml`; subsequent TOML reload or client restart restores the config-file baseline.
- **Windows accessibility auto-detection with explicit overrides:** When configured to follow the system (and as the `system` fallback baseline), the Windows client host queries and live-tracks Windows high contrast (`SPI_GETHIGHCONTRAST`), system transparency preference, and reduced motion (`SPI_GETCLIENTAREAANIMATION`), updating on `WM_SETTINGCHANGE`. Explicit `[appearance]` TOML settings or Command Palette session overrides take precedence. Whenever `high-contrast` or `reduced_transparency` is effective, both the whole-window compositor backdrop ([ADR 0026](./0026-unified-window-backdrop-tint-chain.md)) and in-window `GlassPanel`/`ControlBackdrop` surfaces degrade to opaque solid surfaces with crisp borders and visible keyboard focus rings.

## Consequences

- Closes the policy gap left in [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md) while keeping terminal-palette isolation ([ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md)), code-owned material presets ([ADR 0070](./0070-shared-application-glass-presets-with-local-overrides.md)), and confirmation overlay safety ([ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md)) intact.
- Avoids implicit `config.toml` mutations and merge conflicts from Command Palette commands.
- Requires propagating `[appearance]` settings through `harbor-server` and `harbor-ipc` (`ConfigUpdateDto`) to `harbor.exe`, and observing Windows `WM_SETTINGCHANGE` and backdrop degradation in the client host.
