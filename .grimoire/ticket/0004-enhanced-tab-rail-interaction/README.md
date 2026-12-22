# Enhanced Tab Rail Interaction

**Source:** [Spec 0071](../../spec/0071-enhanced-tab-rail-interaction.md), GitHub Issue [#295](https://github.com/wangjq4214/harbor/issues/295)
**Ticket folder:** `.grimoire/ticket/0004-enhanced-tab-rail-interaction/`

## Overview

Upgrade Harbor's vertical `tab_rail` from a purely width-driven two-state rail (`Expanded` / `Compact`) into a three-state sidebar (`Expanded` / `Compact` / `Hidden`) with window-local manual toggles, narrow-window clamping, a `150ms` hover-expand flyout overlay in `Compact` mode, and a top-left floating liquid-glass button with attention badge and `150ms` hover popover in `Hidden` mode — while keeping persistent chrome free of `BackdropFilter` ([ADR 0129](../../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)) and degrading cleanly under `reduced_transparency` / `HighContrast`.

## Delivery Surfaces

- **Rail state, commands & keybindings (`harbor-app`, `harbor-app-ui`):** Three-state `RailPresentation`, remembered docked preference, narrow-window clamp (`< 900dp`), `app.toggle-tab-rail-compact` (`Ctrl+Shift+\`), `app.toggle-tab-rail-hidden` (`Ctrl+Shift+B`), Command Palette entries, and rail UI toggle controls.
- **Host hover-dwell timer & Compact flyout (`harbor-app`, `src/shell.rs`, `harbor-app-ui`):** Deterministic `150ms` `RailHoverController` integrated with `src/shell.rs::about_to_wait` deadline arbitration ([ADR 0088](../../adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md)), plus zero-reflow `Compact` `Portal` flyout overlay with drag/context-menu guards and immediate dismiss on `Escape` / exclusive popups.
- **Hidden floating button, attention badge & glass popover (`harbor-app-ui`, docs/gates):** Zero-width `Hidden` layout, top-left floating glass button with `TabSnapshot.needs_attention` badge/count ([ADR 0127](../../adr/0127-agent-progress-status-notifications-and-attention-navigation.md)), `150ms` glass hover popover (click tab dismisses while staying hidden; click button restores docked rail), opaque/high-contrast degradation, and final verification gates.

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0002 | Compact hover-expand flyout depends on the three-state `RailPresentation`, remembered docked preference, narrow-window clamp, and toggle commands |
| T0001 | T0003 | Hidden floating button and popover depend on the `Hidden` state, restore semantics, and `app.toggle-tab-rail-hidden` command |
| T0002 | T0003 | Hidden popover reuses the `150ms` `RailHoverController`, `src/shell.rs::about_to_wait` deadline wiring, shared flyout/popover chrome, and interaction guards introduced in T0002 |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001, T0002, T0003 | Shared edits in `crates/harbor-app/src/tab_view.rs`, `crates/harbor-app-ui/src/tab_rail.rs`, and `crates/harbor-app-ui/src/workspace.rs` | Execute sequentially (`T0001` → `T0002` → `T0003`) to keep intermediate states valid and avoid merge conflicts on the same UI composition functions. |
| T0002, T0003 | Liquid-glass `BackdropFilter` cost and accessibility fallback ([ADR 0129](../../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)) | Route both overlays and the floating button through one shared `GlassAppearance` helper respecting `opaque_surfaces()`, keeping `0` `BackdropFilter` nodes on persistent docked rail chrome and in opaque/high-contrast modes. |

## Recommended Order

1. `T0001` — Three-state `RailPresentation`, remembered docked preference, narrow-window clamp, commands (`Ctrl+Shift+\`, `Ctrl+Shift+B`), and rail toggle controls.
2. `T0002` — Deterministic `150ms` hover-dwell timer in `harbor-app`/`src/shell.rs` and zero-reflow `Compact` hover-expand `Portal` flyout.
3. `T0003` — `Hidden` zero-width layout, top-left floating liquid-glass button with attention badge, `150ms` glass hover popover, opaque degradation verification, and full local quality gates.

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-rail-presentation-state-commands-and-keybindings.md](./T0001-rail-presentation-state-commands-and-keybindings.md) | Three-state `RailPresentation`, narrow-window clamping, manual preference memory, `app.toggle-tab-rail-compact`/`app.toggle-tab-rail-hidden` commands (`Ctrl+Shift+\`, `Ctrl+Shift+B`), and rail UI controls |
| T0002 | [T0002-compact-hover-expand-flyout-and-host-dwell-timer.md](./T0002-compact-hover-expand-flyout-and-host-dwell-timer.md) | `150ms` `RailHoverController` wired to `src/shell.rs::about_to_wait` and zero-reflow `Compact` `Portal` hover-expand flyout with drag/menu/Escape/popup guards |
| T0003 | [T0003-hidden-floating-glass-button-attention-badge-and-popover.md](./T0003-hidden-floating-glass-button-attention-badge-and-popover.md) | `Hidden` zero-width layout, top-left floating glass button with `needs_attention` badge, `150ms` hover popover, click-to-restore, opaque degradation, and final GPU/quick checks |
