# Unified Product Theme System and Live Appearance Switching

**Source:** [Spec 0061](../../spec/0061-unified-product-theme-and-live-appearance-switching.md), GitHub Issue #247, [ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)
**Ticket folder:** `.grimoire/ticket/0001-unified-product-theme-system/`

## Overview

Deliver Issue #247 (`[N13] Unified product theme system and live appearance switching`) end to end:

- Unify design tokens across side rail, tabs, pane splitters, command palette, search bar, and confirmation overlays (plus consistency with Quick Save, notifications, and disconnect overlay) while keeping terminal glyphs and confirmation dialogs sharp and readable.
- Support built-in application presets (`system` default, `dark`, `light`, `high-contrast`) and accessibility fallbacks (`reduced_transparency`, `reduced_motion`, high-contrast auto-detection with explicit overrides) isolated from terminal `[colors]` ([ADR 0058](../../adr/0058-terminal-themes-separate-from-application-appearance.md)) and without raw shader knobs in `config.toml` ([ADR 0070](../../adr/0070-shared-application-glass-presets-with-local-overrides.md)).
- Support live `[appearance]` TOML reload and non-persisting Command Palette appearance switching ([ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).
- Preserve confirmation overlay safety ([ADR 0111](../../adr/0111-in-window-liquid-glass-confirmation-overlay.md)) and produce Windows runtime/visual evidence and bilingual user documentation ([ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md)).

## Delivery Surfaces

- Configuration & IPC: `harbor-config`, `harbor-ipc`, `harbor-server`
- Application state & commands: `harbor-app` (`WorkspaceUiController`, `AppCommand`, `workspace/palette.rs`)
- Widget & UI styling: `harbor-widget` (`Theme`, `SplitPane`), `harbor-app-ui` (`appearance.rs`, `design_system.rs`, `workspace.rs`, `tab_rail.rs`, `palette.rs`, `search_bar.rs`, `confirmation.rs`, `quick_save.rs`, `notifications.rs`, `disconnect.rs`)
- Windows Host: `src/` (`remote_session.rs`, `backdrop.rs`, `event.rs`, `window_helpers.rs`)
- Verification & User Docs: `docs/verification/`, `docs/app/configuration.md`, `docs/app/commands.md`, `docs/zh-CN/app/configuration.md`, `docs/zh-CN/app/commands.md`

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0003 | Command Palette session overrides and reload-reset semantics depend on `[appearance]` settings and `ConfigUpdateDto` state in `harbor-app`. |
| T0001 | T0004 | Host accessibility/theme reconciliation and backdrop degradation depend on receiving configured `[appearance]` settings from `ConfigUpdateDto`. |
| T0002 | T0003 | Palette switching commands must drive the unified appearance model and tokens exposed by `harbor-app-ui`. |
| T0002 | T0004 | Host OS signal updates and active/inactive window state feed into the unified `harbor-app-ui` appearance inputs. |
| T0003, T0004 | T0005 | Windows visual evidence, quality gates, and bilingual user docs require all runtime behavior to be implemented and verifiable. |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001, T0002 | Shared boundary between `harbor-app` state and `harbor-app-ui` root props | Keep `harbor-config`/`harbor-ipc`/`harbor-server` data model in T0001 and `harbor-widget`/`harbor-app-ui` visual tokens/presets in T0002; converge via a small effective-appearance struct in T0003/T0004. |
| T0003, T0004 | Both touch `WorkspaceUiController` (`harbor-app`) and `src/remote_session.rs` | T0003 owns Command Palette `AppCommand` catalog + session-override state/reload-clear; T0004 owns Win32 OS-signal observation + backdrop coordination + window focus/DPI plumbing. |

## Recommended Order

1. Start **T0001** and **T0002** (can execute in parallel).
2. Next execute **T0003** and **T0004** (can execute in parallel once T0001 and T0002 land, coordinating edits to `WorkspaceUiController`).
3. Finish with **T0005** for full verification, `docs/verification/` evidence, and bilingual documentation updates.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-appearance-config-and-ipc-contract.md](./T0001-appearance-config-and-ipc-contract.md) | `[appearance]` TOML schema, atomic reload, and IPC propagation |
| T0002 | [T0002-unified-product-theme-tokens-and-surfaces.md](./T0002-unified-product-theme-tokens-and-surfaces.md) | Unified design tokens, presets, opaque fallbacks, and all 6 UI surfaces |
| T0003 | [T0003-live-command-palette-appearance-switching.md](./T0003-live-command-palette-appearance-switching.md) | Command Palette appearance commands with non-persisting live override |
| T0004 | [T0004-windows-host-accessibility-backdrop-and-window-state.md](./T0004-windows-host-accessibility-backdrop-and-window-state.md) | Windows OS theme/accessibility tracking, opaque backdrop fallback, active/inactive & DPI |
| T0005 | [T0005-windows-verification-evidence-and-bilingual-docs.md](./T0005-windows-verification-evidence-and-bilingual-docs.md) | Runtime/visual evidence, quality gates, and bilingual user docs |
