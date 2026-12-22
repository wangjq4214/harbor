# Tab Rail Action Simplification, Idle Ghost Button, and Morph-From-Button Popover

**Spec ID:** 0073
**Status:** Draft
**Date:** 2026-12-22
**Sources:** Conversation refinement (`grimoire-refine`), [Spec 0071](./0071-enhanced-tab-rail-interaction.md), [Spec 0072](./0072-widget-animation-api-and-tab-rail-transitions.md), [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0064](../adr/0064-widget-and-application-component-ownership.md), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0077](../adr/0077-extensible-exclusive-application-popups.md), [ADR 0088](../adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md), [ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md), [ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md)

## Requirements

- **Tab rail action bar simplification (`crates/harbor-app-ui/src/tab_rail.rs`):**
  - Reduce the bottom action bar in `rail_contents` from 5 buttons to **2 new-tab buttons only**: `+` ("New terminal", `TabCommand::New`) and `v` ("New from profile", `AppCommand::OpenProfileChooser`).
  - Remove `Save preset`, `Toggle compact rail`, and `Hide tab rail` buttons from the rail action bar across `Docked` (`Expanded` / `Compact`), `CompactFlyout`, and `HiddenPopover`.
  - Keep `app.toggle-tab-rail-compact` (`Ctrl+Shift+\`), `app.toggle-tab-rail-hidden` (`Ctrl+Shift+B`), and `SaveCurrentSession` fully accessible through Command Palette and `[keybindings]` ([ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md)).
  - Retain the `Pin tab rail` button in the `HiddenPopover` header so users can restore docking from the expanded popover.
- **Idle ghost transparency for the `Hidden` floating button (`crates/harbor-app/src/rail_hover.rs`, `crates/harbor-app/src/workspace.rs`, `crates/harbor-app-ui/src/tab_rail.rs`):**
  - Track an idle timer when `RailPresentation::Hidden` using the existing deterministic `WorkspaceUiController::advance_rail_hover(now)` / `src/shell.rs::about_to_wait` deadline arbitration contract ([ADR 0088](../adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md)), with no polling thread.
  - After being idle without pointer hover/interaction on the button or popover (provisional default `2.5s`) and when `attention_count == 0`, transition the floating button smoothly into an ultra-transparent ghost state (low foreground/chrome alpha and reduced/disabled backdrop blur/refraction) so terminal content behind it remains clearly readable.
  - When `attention_count > 0` (`TabSnapshot.needs_attention` per [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md)), keep the button clearly visible (at minimum keeping the attention badge bright and unobscured rather than fading into ghost transparency).
  - Entering the button with the pointer or opening the popover restores normal active visibility; leaving restarts the idle countdown.
  - Implement the transparency transition using color alpha and backdrop material/blur interpolation driven by `harbor-widget` animation ([ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md)) without adding `wgpu` offscreen subtree `Opacity` layers.
  - Honor `reduced_motion` (instant snap, `0` animation frames, no `Poll`) and `opaque_surfaces()` (`reduced_transparency` / `HighContrast` emit `0` `BackdropFilter` nodes per [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0129](../adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md)).
- **Morph-from-button `Hidden` popover expansion (`crates/harbor-app-ui/src/tab_rail.rs`):**
  - Replace the separate vertically stacked button + popover `Column` in `hidden_rail_portal` with a single morphing `Portal` surface anchored at the floating button's top-left origin (`8dp, 8dp`).
  - Animate both width and height smoothly from the floating button's collapsed dimensions to the expanded popover dimensions (`200dp` width × available height) with rounded clipping (`ClipBehavior::AntiAlias`) via `harbor-widget` `Presence` / `TransitionSpec` ([ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md)).
  - Hide the floating button once expanded (the popover *is* the expanded button; collapsing shrinks back into the floating button).
  - Clicking the collapsed floating button before hover-open (`< 150ms`) still restores and pins the docked rail immediately; once expanded, clicking the `Pin tab rail` button in the popover header restores and pins the docked rail.
  - Preserve `150ms` hover dwell open/close, mid-flight retargeting on hover re-entry, drag/group-context-menu hold locks, immediate dismissal on `Escape` / exclusive popup / tab activation, `reduced_motion` instant snap, and `0` `BackdropFilter` nodes when `opaque_surfaces()` is true.

## Solution

Trim the `actions` list in `rail_contents` (`crates/harbor-app-ui/src/tab_rail.rs`) to the two new-tab actions while keeping all existing `AppCommand` definitions, Command Palette entries, and default keybindings unchanged ([ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md)).

Extend `RailHoverController` (`crates/harbor-app/src/rail_hover.rs`) and `WorkspaceUiController::advance_rail_hover(now)` (`crates/harbor-app/src/workspace.rs`) with a deterministic idle countdown while in `RailPresentation::Hidden`, arbitrable alongside the existing `150ms` hover dwell deadline through `src/shell.rs::about_to_wait` ([ADR 0064](../adr/0064-widget-and-application-component-ownership.md), [ADR 0088](../adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md)).

Update `hidden_rail_portal` (`crates/harbor-app-ui/src/tab_rail.rs`) to compose a single `Portal` surface using `harbor_widget::view!`, `GlassAppearance`, and `harbor-widget` animation (`Presence` / `TransitionSpec`) ([ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md)). When collapsed, the surface renders the floating button styled by the idle ghost progress (or kept visible when `attention_count > 0`); when opening/open/closing, the single clipped surface interpolates width and height from the button's collapsed origin/size (`8dp, 8dp`) to `200dp × available height`, hiding the floating button once expanded and shrinking cleanly back when closed.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Tab rail action bar | `crates/harbor-app-ui/src/tab_rail.rs` → `harbor-app` commands | `TabCommand::New`, `AppCommand::OpenProfileChooser`, existing registry entries for `SaveCurrentSession`, `app.toggle-tab-rail-compact`, `app.toggle-tab-rail-hidden` | 2-button bottom action bar (`+`, `v`) across `Docked`, `CompactFlyout`, and `HiddenPopover`; `Pin tab rail` preserved in `HiddenPopover` header |
| Hidden button idle deadline | `crates/harbor-app/src/{rail_hover.rs, workspace.rs}` ↔ `src/shell.rs::about_to_wait` | `RailPresentation::Hidden`, hover/popover occupancy, `Instant` | Deterministic `(changed: bool, next_deadline: Option<Instant>)` idle-ghost transition state with no polling thread |
| Morphing hidden portal & ghost styling | `crates/harbor-app-ui/src/tab_rail.rs` → `harbor-widget` animation API, `Portal`, `GlassAppearance` | `attention_count`, idle state, `Presence` / `TransitionSpec`, `ResolvedAppearance`, `reduced_motion` | Single top-left morphing `Portal` (`8dp, 8dp` origin → `200dp × available height`), ghost alpha/backdrop interpolation without `wgpu` subtree `Opacity` layers, hidden button when expanded, and `0` `BackdropFilter` nodes when `opaque_surfaces()` is true |

## End-to-End Tests

### Simplified two-button rail action bar across all surfaces
- **Given:** Tabs are open and the user views the rail in `Expanded`, `Compact`, `CompactFlyout`, and `HiddenPopover`.
- **When:** Inspecting the rail action bar controls and invoking `Ctrl+Shift+\`, `Ctrl+Shift+B`, or Command Palette entries for Compact, Hidden, and Save preset.
- **Then:** Every rail surface renders only `+` ("New terminal") and `v` ("New from profile") in the bottom action bar (`Save preset`, `Toggle compact rail`, and `Hide tab rail` are absent); `HiddenPopover` still shows `Pin tab rail` in its header; Command Palette and default keybindings continue to toggle Compact/Hidden and save presets.

### Hidden floating button idle ghost transparency and attention preservation
- **Given:** The rail is `Hidden`.
- **When:** With `attention_count == 0`, the pointer stays away past the idle delay (`2.5s`), then hovers the button, then leaves again; repeat with at least one tab having `needs_attention == true`.
- **Then:** With `attention_count == 0`, the button transitions smoothly to the ultra-transparent ghost state (reduced foreground/chrome alpha and reduced/disabled blur/refraction) and wakes immediately on pointer hover or popover open; with `attention_count > 0`, the button (at minimum the attention badge) stays clearly visible instead of fading to ghost transparency.

### Morph-from-button expansion, hidden button when open, and restore flows
- **Given:** The rail is `Hidden`.
- **When:** The user hovers the floating button for `150ms` so the popover opens, observes intermediate transition frames and the settled open state, then leaves for `150ms` to close; repeat with a mid-flight pointer re-entry, with a pre-open click (`< 150ms`), with clicking `Pin tab rail` in the expanded popover header, and with immediate dismiss (`Escape`, exclusive popup, tab activation).
- **Then:** A single clipped `Portal` surface anchored at `(8dp, 8dp)` expands smoothly in both width and height from button size to `200dp × available height`; the floating button is hidden once expanded and reappears as the surface collapses back; pre-open click and expanded `Pin tab rail` both restore docking; mid-flight re-entry retargets cleanly; hold locks and immediate-dismiss triggers remain intact.

### Reduced motion instant snap and opaque-surface degradation
- **Given:** `reduced_motion == true`, and separately `opaque_surfaces() == true` (`reduced_transparency` or `HighContrast`).
- **When:** The `Hidden` button transitions between idle ghost and active states, or morphs open/closed into the popover.
- **Then:** Under `reduced_motion`, both ghost transparency and morph geometry snap immediately in `0` animation frames with no `ControlFlowEffect::Poll`; under `opaque_surfaces()`, the button and morphed popover emit `0` `BackdropFilter` nodes across all states and transition frames.

## Decisions

- **Choice:** Keep only the 2 new-tab buttons (`+` "New terminal" and `v` "New from profile") in the rail bottom action bar across `Docked`, `CompactFlyout`, and `HiddenPopover`; remove `Save preset`, `Toggle compact rail`, and `Hide tab rail`.
  - **Reason/source:** Confirmed by the user during `grimoire-refine`; mirrors minimal IDE chrome while preserving full access via Command Palette and `[keybindings]` ([ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md)).
- **Choice:** Keep the `Hidden` floating button clearly visible (at minimum keeping the attention badge bright and unobscured) when `attention_count > 0`, and fade to ghost transparency after idle only when `attention_count == 0`.
  - **Reason/source:** Confirmed by the user during `grimoire-refine`; preserves attention discoverability established by [ADR 0127](../adr/0127-agent-progress-status-notifications-and-attention-navigation.md).
- **Choice:** Morph the `Hidden` popover in place from the floating button's origin/size, hide the floating button once expanded, and keep the `Pin tab rail` button in the expanded popover header alongside direct click-to-restore when collapsed.
  - **Reason/source:** Confirmed by the user during `grimoire-refine`; eliminates redundant floating button chrome while keeping docking recovery discoverable.
- **Provisional assumptions (low-risk, reversible):**
  - Idle timeout defaults to `2.5s` (driven deterministically by `advance_rail_hover(now)` without polling threads).
  - Ghost state foreground/chrome alpha falls around `0.22–0.28` with backdrop blur/refraction reduced or disabled so underlying terminal text remains readable.
  - Expanded morphed popover uses the full available portal height (`200dp × available height`), matching docked rail height.

## Test Plan

- **Unit tests (`crates/harbor-app`):**
  - `RailHoverController` idle timer: deadline emitted while `Hidden` and unhovered, reset on hover/popover open/dismiss, cancelled when exiting `Hidden`, and coexisting cleanly with the `150ms` hover dwell deadline.
- **UI and workspace tests (`crates/harbor-app-ui`):**
  - Action bar contains only `new-terminal` and `new-profile` across `Expanded`, `Compact`, `CompactFlyout`, and `HiddenPopover`; `popover-pin-rail` stays present in `HiddenPopover` header; Command Palette and default keybindings still trigger Compact/Hidden/Save preset.
  - `Hidden` button ghost state engages after idle only when `attention_count == 0`, wakes on hover, and stays visible when `attention_count > 0`.
  - Single morphing `Portal` expands width and height from button origin `(8dp, 8dp)` to `200dp × available height`, hides the collapsed button when expanded, supports pre-open click and `popover-pin-rail` restore, preserves `150ms` dwell, hold guards, mid-flight retargeting, and immediate dismissal.
  - `reduced_motion` snaps instantaneously with `0` animation frames and no `Poll`; `opaque_surfaces()` emits `0` `BackdropFilter` nodes across active, ghost, and morphing frames.
- **GPU / visual check:**
  - `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`
- **Quality gate:**
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`

## Out of Scope

- Modifying the `wgpu` rendering pipeline for offscreen subtree `Opacity` or 2D `Transform` layers.
- Adding idle timeout or rail presentation preferences to `config.toml` or `harbor-ipc`.
- Changing `Compact` hover-expand flyout geometry or `Tab Group` disclosure animations.

## Future Evolution

- Workspace layout persistence (`#250`) can store rail presentation preferences once session restoration lands.
- If future transitions require subtree opacity fades beyond color-alpha/backdrop interpolation and clipped geometry, introduce scene-level `Opacity` under a separate ADR.
