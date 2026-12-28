# Pane Control Islands and Full Workspace Overlays Liquid Glass Redesign

**Ticket ID:** T0008
**Source:** [Spec 0089](../../spec/0089-liquid-glass-engine-and-ui-redesign.md) (R6.2, R7.2, R7.3), [ADR 0111](../../adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0137](../../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md), [ADR 0147](../../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)
**Status:** Todo

## Goal

Redesign multi-pane top controls into hover-expanding `GlassGroup` control islands (preserving full terminal vertical height) and upgrade all Harbor floating overlays, popups, and menus (`SearchBar`, `CommandPalette`, `GroupPopup`, `ProfileChooser`, `Confirmation`, `QuickSave`, `Resume`, `Scratchpad`, `Notifications`, `Tooltip`, context menus) onto the unified iOS 27 optical language, `GlassGroup` button clusters, `ProgressiveBlur`, `GlassHighlight`, and `Morph` transitions.

## Affected Surfaces

- `crates/harbor-app-ui/src/workspace/pane_overlays.rs` & `crates/harbor-app-ui/src/workspace.rs` (multi-pane resting indicator + hover-expanding `GlassGroup` control island, Broadcast & Maximized pills, pane drag ghost card)
- `crates/harbor-app-ui/src/search_bar.rs` (iOS 27 glass capsule, internal toggle/nav buttons in `GlassGroup`, clear input well)
- `crates/harbor-app-ui/src/palette.rs` (`ProgressiveBlur` result scroll edges, `GlassHighlight` sliding hover/selection capsule, elevated input surface, crisp keycaps)
- `crates/harbor-app-ui/src/group_popup.rs`, `confirmation.rs`, `quick_save.rs`, `quick_save/project_review.rs`, `resume_overlay.rs`, `scratchpad.rs`, `notifications.rs`, `disconnect.rs`
- `crates/harbor-app-ui/src/workspace/tests/*` (`search.rs`, `palette_*.rs`, `popups.rs`, `profile_chooser.rs`, `notifications.rs`, `quick_save.rs`, `scratchpad.rs`)

## Approach

- Redesign `PaneHoverPill` and resting top-center indicator into a sleek, compact multi-pane floating control island (`0` vertical terminal space stolen; smooth hover expansion into a `GlassGroup` cluster); visually unify `Broadcast` (high-visibility warning tint preserving ADR 0124 safety) and `Maximized` pills, keeping all Liquid Glass strictly on floating overlay layers per revised ADR 0147.
- Upgrade `SearchBar` with balanced Squircle geometry, crisp input well separation, and `GlassGroup`-grouped `Aa` / `.*` / scope / prev-next controls with `Flex` + `Glow` feedback.
- Upgrade `CommandPalette`, `ProfileChooser`, and `GroupPopup` with `ProgressiveBlur` over scrollable lists, `GlassHighlight` sliding row selection, and `Morph` liquid opening for anchored popups and context menus.
- Apply the unified `GlassAppearance` recipes and refined spacing/typography hierarchy to `Confirmation` (preserving `Confirmation Input Gate` and `PopupSlot` exclusivity per ADR 0111), `QuickSave`, `Resume`, `Scratchpad` (floating terminal glass frame + minimized corner pill preserving ADR 0137 layering), `Notifications` (top-right non-focus-stealing), and `Tooltip`.

## Dependencies and Coordination

- **Blocked by:** T0007 (consumes rebalanced `GlassAppearance`, `design_system.rs` tokens, and WARP/opaque degradation wiring).
- **Blocks:** T0010.
- **Coordination risks:** Preserve all existing keyboard shortcuts, `PopupSlot` single-slot exclusivity, `FocusScope::modal(true)` input gating on Confirmation, and `Scratchpad` portal layering invariants.

## Acceptance

- [ ] Multi-pane tabs show a compact resting top indicator that smoothly expands on hover into a `GlassGroup` control island without reducing terminal row count; Broadcast and Maximized pills match the unified Liquid Glass hierarchy while retaining high-contrast Broadcast safety styling.
- [ ] `SearchBar`, `CommandPalette`, `GroupPopup`, `ProfileChooser`, `Confirmation`, `QuickSave`, `Resume`, `Scratchpad`, `Notifications`, `Tooltip`, and context menus all adopt the upgraded iOS 27 recipes, `GlassGroup` clusters, `ProgressiveBlur` lists, `GlassHighlight` rows, and `Morph` anchored menu opening where applicable.
- [ ] All workspace overlay test suites (`search`, `palette_*`, `popups`, `profile_chooser`, `quick_save`, `scratchpad`, `notifications`, `confirmation`) pass, including `PopupSlot` exclusivity and `Confirmation Input Gate` safety.
- [ ] Under `reduced_transparency`, `HighContrast`, and WARP, every overlay and pane island degrades to opaque solid surfaces (`0` glass primitives, `0` backdrop VRAM); under `reduced_motion`, all `Morph`/`Flex`/`GlassHighlight` transitions snap immediately with `0` `Poll` frames.
- [ ] Visual verification directly in the main Harbor application (`harbor-app`) covers multi-pane hover-expanding control islands, Broadcast/Maximized pills, `SearchBar`, `CommandPalette`, `GroupPopup`, `ProfileChooser`, `Confirmation`, `QuickSave`, `Resume`, `Scratchpad`, `Notifications`, `Tooltip`, and context menus across Dark, Light, HighContrast, `reduced_transparency`, and `reduced_motion`.
- [ ] WARP `gpu::` regression (`$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`) and `pwsh -NoProfile -File scripts/dev/check_quick.ps1` pass cleanly.

## Out of Scope

- Permanent per-pane titlebars consuming vertical terminal rows.
- Follow-up `GlassSwitch`, `GlassSlider`, and `GlassPad` widgets (T0009).
