# Unified Product Theme System and Live Appearance Switching

**Spec ID:** 0061
**Status:** Draft
**Date:** 2026-12-18
**Sources:** GitHub Issue #247 (`[N13] Unified product theme system and live appearance switching`), [design-system.md](../../docs/developer/design-system.md), [ADR 0026](../adr/0026-unified-window-backdrop-tint-chain.md), [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [Spec 0030](./0030-command-palette.md), and owner refinement (2026-12-18).

## Requirements

- **R1 — Unified design tokens across chrome and overlays:** Unify semantic design tokens (spacing, corner radii, borders, focus rings, separators, elevation/surface roles, and active/inactive window styling) across the side rail and tabs (`crates/harbor-app-ui/src/tab_rail.rs`), pane splitters (`SplitPane` in `crates/harbor-app-ui/src/workspace.rs` and `crates/harbor-widget/src/widgets/split_pane.rs`), command palette (`crates/harbor-app-ui/src/palette.rs`), search bar (`crates/harbor-app-ui/src/search_bar.rs`), and confirmation overlays (`crates/harbor-app-ui/src/confirmation.rs`), while preserving consistency with existing Quick Save, notification, and disconnect surfaces. Keep terminal glyphs and confirmation dialogs sharp and readable, and preserve the confirmation overlay safety boundary ([ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md): `FocusScope::modal(true)`, `PopupSlot` exclusivity, safe default focus).
- **R2 — Built-in application appearance presets and terminal-theme isolation:** Provide four built-in application appearance presets: `system` (default, follows Windows light/dark app mode), `dark` (Glacier dark glass), `light` (day-mode glass), and `high-contrast` (opaque high-contrast chrome). Preserve [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md): terminal `[colors]` never recolor application chrome, and application appearance switching never modifies terminal `[colors]`.
- **R3 — Live `[appearance]` TOML configuration and reload:** Add an `[appearance]` configuration section in `config.toml` supporting preset/mode selection (`dark` | `light` | `system` | `high-contrast`) and accessibility fallback overrides (`reduced_transparency`: `system` | `true` | `false`; `reduced_motion`: `system` | `true` | `false`). Startup uses independent field recovery, and manual/watched live reload uses strict complete-candidate atomic acceptance ([ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md)), propagating updates from `harbor-server` through `harbor-ipc` (`ConfigUpdateDto`) to `harbor.exe`. Do not expose raw blur, refraction, or rim shader parameters in `config.toml` ([ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md)).
- **R4 — Live Command Palette appearance switching:** Add appearance-switching commands (`AppCommand`) to the Command Palette catalog (delivering the N05 appearance-switching item previously deferred under [Spec 0030](./0030-command-palette.md)). Switching via the Command Palette applies immediately as an in-memory session override in the running client without writing `config.toml`; a subsequent TOML configuration reload or client restart restores the config-file baseline ([ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).
- **R5 — Opaque / high-contrast, reduced-transparency, and reduced-motion fallbacks:** By default (`system`), the Windows client host detects Windows high contrast (`SPI_GETHIGHCONTRAST`), system transparency preference, reduced motion (`SPI_GETCLIENTAREAANIMATION`), and Windows light/dark app theme on startup and updates live on `WM_SETTINGCHANGE`. Explicit `[appearance]` TOML settings and Command Palette overrides take precedence. When `high-contrast` or `reduced_transparency` is effective, both the window compositor backdrop ([ADR 0026](../adr/0026-unified-window-backdrop-tint-chain.md)) and in-window `GlassPanel`/`ControlBackdrop` surfaces degrade to opaque solid surfaces with crisp borders and visible keyboard focus rings. When `reduced_motion` is effective, suppress decorative or animated UI transitions while keeping state and focus feedback clear.
- **R6 — Active/inactive window states and DPI scaling:** Maintain clear active vs. inactive window chrome differentiation and crisp borders, focus rings, separators, and terminal text across DPI scale changes (such as `1.0x`, `1.5x`, and `2.0x`).
- **R7 — Verification evidence and bilingual documentation:** Record focused automated and GPU (`HARBOR_TEST_GPU=dx12-warp`) tests plus reproducible Windows runtime/visual evidence under `docs/verification/` covering active/inactive windows, DPI changes, high-contrast/opaque fallbacks, chrome readability, and terminal text sharpness. Pass all quality gates (`cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, `python scripts/docs/check_docs.py`), and update bilingual user documentation ([configuration.md](../../docs/app/configuration.md), [commands.md](../../docs/app/commands.md), and `docs/zh-CN/app/` mirrors per [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)) strictly for implemented and evidenced behavior.

## Solution

Resolve an effective product appearance state inside `harbor.exe` by combining three inputs: the latest server-delivered `[appearance]` configuration (`ConfigUpdateDto`), optional live Command Palette session override, and Windows host system/window state (`WM_SETTINGCHANGE` accessibility/theme flags, window active/inactive state, DPI scale, and backdrop availability). Inject a root-level widget `Theme` via `ThemeProvider` and product-level appearance tokens (`harbor-app-ui`) so every chrome and overlay surface derives its colors, spacing, corner radii, borders, focus rings, separators, and glass/opaque material behavior from one shared source of truth.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Config → Server → IPC | `harbor-config` → `harbor-server` → `harbor-ipc` (`ConfigUpdateDto`) | Validated `[appearance]` settings (`mode`/`preset`, `reduced_transparency`, `reduced_motion`) with startup fallback and strict atomic reload | Deterministic `ConfigUpdateDto` propagation to connected clients without exposing raw shader parameters |
| Host OS signals → Workspace controller | `src/` Windows host → `WorkspaceUiController` (`harbor-app`) | Startup queries and live `WM_SETTINGCHANGE` / `Focused` / DPI updates plus `src/backdrop.rs` fallback control | Resolved effective appearance state (preset, opaque/high-contrast, reduced-motion, window active state) and coordinated opaque window backdrop when transparency is disabled |
| Root theme injection → Chrome & overlays | `harbor-app-ui` root → `harbor-widget` (`Theme`, `ControlStyle`, `SplitPane`) and all 6 UI surfaces | Effective appearance state and `ThemeProvider` at workspace root | Consistent semantic tokens, `GlassAppearance` / opaque fallback surfaces, active/inactive chrome contrast, and preserved confirmation modal safety |
| Command Palette → Session override | `palette.rs` / `AppCommand` → `WorkspaceUiController` | Palette-visible appearance commands honoring [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md) availability and focus rules | Immediate in-memory appearance override without touching `config.toml`, cleared on subsequent TOML config reload |

## End-to-End Tests

### E1 — Unified tokens across chrome and overlays in Dark and Light presets
- **Given:** Harbor runs with `[appearance]` set to `dark` and then `light`.
- **When:** Inspecting side rail, tabs, pane splitters, command palette, search bar, and confirmation overlays over quiet and busy terminal content.
- **Then:** All six surfaces share consistent spacing, corner radii, borders, focus rings, separators, and surface hierarchy for each preset while terminal glyphs remain sharp and readable.

### E2 — Live `[appearance]` TOML reload and atomic rejection
- **Given:** Harbor is running with a valid `config.toml`.
- **When:** `[appearance]` is updated to a valid preset/fallback and saved (or manually reloaded), and then edited with an invalid `[appearance]` field value.
- **Then:** The valid update applies live across all open chrome and overlays without restarting; the invalid candidate is rejected atomically while preserving the previous active appearance and surfacing a configuration notice.

### E3 — Command Palette live switching without disk writes
- **Given:** `config.toml` specifies `dark` (or omits `[appearance]`, defaulting to `system`) and Harbor is running.
- **When:** The user switches appearance via the Command Palette (e.g., to `light` or `high-contrast`), checks `config.toml` on disk, and then triggers a config reload.
- **Then:** The UI updates immediately on command execution, `config.toml` on disk remains unmodified, and reloading `config.toml` restores the file's configured baseline.

### E4 — Terminal theme and application appearance isolation ([ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md))
- **Given:** Harbor runs with custom `[colors]` in `config.toml`.
- **When:** Application appearance switches between `dark`, `light`, and `high-contrast`, or when terminal `[colors]` are modified and reloaded.
- **Then:** Terminal `[colors]` changes do not recolor chrome, rail, splitters, or buttons; application appearance switches do not alter terminal foreground, background, cursor, or ANSI/indexed colors.

### E5 — Opaque / high-contrast and reduced-transparency fallbacks
- **Given:** Harbor runs with `system` or explicit `high-contrast` / `reduced_transparency = true`.
- **When:** Windows High Contrast or Windows Transparency off is toggled (`WM_SETTINGCHANGE`), or the user selects `high-contrast` / `reduced_transparency` via TOML or Command Palette.
- **Then:** Both the whole-window compositor backdrop ([ADR 0026](../adr/0026-unified-window-backdrop-tint-chain.md)) and in-window glass surfaces (`GlassPanel`, `ControlBackdrop`) switch to opaque solid surfaces with clear borders and keyboard focus rings while keeping terminal text and dialogs readable.

### E6 — Reduced-motion fallback
- **Given:** Windows `SPI_GETCLIENTAREAANIMATION` is disabled (with `reduced_motion = "system"`) or `reduced_motion = true` is configured.
- **When:** Opening/closing overlays, switching tabs/selections, or triggering hover/focus transitions.
- **Then:** Decorative or animated visual transitions are suppressed while selection, focus, and state indicators remain immediately comprehensible.

### E7 — Active/inactive window states and DPI changes
- **Given:** Harbor displays split panes, tabs, and overlays at `1.0x`, `1.5x`, and `2.0x` DPI scales.
- **When:** Focusing and unfocusing the Harbor window and moving/scaling across DPI changes.
- **Then:** Active and inactive window chrome states are visually distinguishable, and borders, focus rings, separators, and terminal glyphs stay sharp without clipping or hit-region drift.

### E8 — Confirmation overlay safety boundary preserved ([ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md))
- **Given:** A multiline paste or OSC 52 confirmation overlay is triggered under `dark`, `light`, `high-contrast`, or `reduced_transparency`.
- **When:** The confirmation overlay opens and the user presses Enter or keyboard/pointer shortcuts.
- **Then:** Modal input gating (`FocusScope::modal(true)`), `PopupSlot` single-slot exclusivity, safe default Cancel/Deny focus, and readable preview/button labels remain intact.

## Decisions

- **Built-in application-only presets (`system` default, `dark`, `light`, `high-contrast`):** Preserves [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md) separation from terminal palettes; recorded in [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md).
- **In-memory session override for Command Palette switching:** Avoids implicit `config.toml` writes and merge conflicts while keeping TOML reload as the persisted source of truth; recorded in [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md).
- **Windows accessibility auto-detection + explicit TOML/Command Palette overrides:** Combines live `WM_SETTINGCHANGE` responsiveness with deterministic overrides for user control and automated/visual testing; recorded in [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md).
- **Code-level material recipes:** Retains [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md); no shader parameters in `config.toml`.
- **Bilingual external user documentation:** Follows [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md) for English and `zh-CN` public guides (`configuration.md`, `commands.md`).

## Test Plan

- **Automated unit & mounted UI tests:** Cover `[appearance]` parsing/fallback/atomic reload (`harbor-config`), IPC round-trip (`harbor-ipc`, `harbor-server`), `WorkspaceUiController` override/reload precedence, token/theme resolution across all presets and active/inactive states (`harbor-app-ui`), `SplitPane` divider/theme styling (`harbor-widget`), and Command Palette appearance commands (`harbor-app`).
- **Offscreen GPU tests (`HARBOR_TEST_GPU=dx12-warp`):** Verify glass vs. opaque/high-contrast rendering, chrome readability, and sharp terminal text across `dark`, `light`, `high-contrast`, and `1.0x`/`1.5x`/`2.0x` DPI targets.
- **Windows runtime & visual evidence:** Capture reproducible native Windows screenshots and command/check logs under `docs/verification/` covering active/inactive windows, DPI changes, high-contrast/opaque fallbacks, chrome readability, and terminal text sharpness.
- **Repository quality gates:** Run `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, and `python scripts/docs/check_docs.py`.

## Out of Scope

- Mandatory full-scene refraction (tracked separately in N14).
- Weakening confirmation overlay safety boundaries ([ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md)).
- Built-in terminal color-scheme catalogs or coupling terminal palettes to chrome colors ([ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md)).
- Exposing blur/refraction/rim shader parameters in `config.toml` ([ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md)).
- Implicitly writing `config.toml` from Command Palette appearance commands ([ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).
