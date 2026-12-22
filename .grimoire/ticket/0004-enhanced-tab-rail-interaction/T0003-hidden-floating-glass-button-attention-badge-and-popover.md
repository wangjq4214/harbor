# Hidden Floating Glass Button, Attention Badge, and Hover Popover

**Ticket ID:** T0003
**Source:** [Spec 0071](../../spec/0071-enhanced-tab-rail-interaction.md), GitHub Issue [#295](https://github.com/wangjq4214/harbor/issues/295)
**Status:** Todo

## Goal

Complete the `Hidden` rail experience with a top-left floating liquid-glass button via `Portal` (zero docked layout width), an aggregated pending-attention indicator from `TabSnapshot.needs_attention` ([ADR 0127](../../adr/0127-agent-progress-status-notifications-and-attention-navigation.md)), a `150ms` hover glass popover for quick tab/group access, and click-to-restore docking — followed by opaque/high-contrast checks, GPU tests, and quick local gates.

## Affected Surfaces

- `crates/harbor-app-ui/src/tab_rail.rs` and `crates/harbor-app-ui/src/workspace.rs` — render the top-left collapsed floating button + attention badge/count + `Hidden`-mode `150ms` hover rail popover inside `Portal` using `harbor_widget::view!` and the shared `GlassAppearance` helper from `T0002`.
- `crates/harbor-app-ui/src/appearance.rs` (only if a preset helper is needed for the floating button/popover; respect `opaque_surfaces()` per [ADR 0121](../../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md) and [ADR 0129](../../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)).
- UI, attention-badge, and GPU tests in `crates/harbor-app-ui` and `crates/harbor-app`.
- Keybinding/workspace documentation check (update EN/ZH docs only if keybinding reference tables list default shortcuts and require parity).

## Approach

- Compute pending attention count from `TabUiState.snapshots` where `snapshot.needs_attention` is true; display a visible dot/count badge on the floating button when count `> 0` and omit it when `0`.
- Reuse `RailHoverController` and the `150ms` open/close dwell from `T0002` for the floating button ↔ popover pair, including drag/context-menu hold locks and immediate dismiss on `Escape` or exclusive popups.
- On tab activation from inside the `Hidden` popover, dispatch tab activation and immediately dismiss the popover while leaving the rail `Hidden`.
- Clicking the top-left floating button (or an explicit pin/restore control inside the popover) dispatches restore/toggle-hidden off so the docked rail returns to the remembered docked preference (clamped to `Compact` if narrow).
- Keep all floating chrome strictly legible in `reduced_transparency` / `HighContrast` (`opaque_surfaces()`), emitting `0` `BackdropFilter` nodes.

## Dependencies and Coordination

- **Blocked by:** `T0001` (`Hidden` state, restore semantics, toggle command), `T0002` (`RailHoverController`, `src/shell.rs` deadline arbitration, shared glass overlay helper).
- **Blocks:** None.
- **Coordination risks:** Shared files (`tab_rail.rs`, `workspace.rs`).

## Acceptance

- [ ] When `RailPresentation::Hidden`, the docked rail consumes `0dp` width and the terminal viewport claims full window width.
- [ ] A top-left floating liquid-glass button renders via `Portal` (`view!` + `GlassAppearance`) and displays a pending attention badge/count whenever one or more tabs have `needs_attention == true`.
- [ ] Hovering the collapsed button for `150ms` opens a liquid-glass floating rail popover for tab switching and group access; leaving the combined trigger+popover region closes it after `150ms`.
- [ ] Activating a tab from the popover switches tabs and immediately dismisses the popover while keeping the rail `Hidden`; clicking the floating button (or pin/restore control) restores the docked rail to the remembered docked preference (clamped to `Compact` if narrow).
- [ ] Active tab drag or open group context menu keeps the popover open; `Escape` or opening an exclusive popup dismisses it immediately.
- [ ] Under `reduced_transparency` / `HighContrast` (`opaque_surfaces()`), the floating button and popover render opaque solid surfaces with `0` `BackdropFilter` nodes.
- [ ] Relevant UI/unit tests pass, `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1` passes, and `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes.

## Out of Scope

- Persisting `Hidden` state to `config.toml` or `harbor-ipc` (deferred to `#250`).
- Changing `OSC 7501` / `OSC 9;4` / notification protocol semantics ([ADR 0127](../../adr/0127-agent-progress-status-notifications-and-attention-navigation.md)).
