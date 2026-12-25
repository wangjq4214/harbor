# Quick Pane Layout Presets and Hover-Pill Controls

**Spec ID:** 0085
**Status:** Draft
**Date:** 2026-12-25
**Sources:** [Issue #361](https://github.com/wangjq4214/harbor/issues/361), [Issue #275](https://github.com/wangjq4214/harbor/issues/275) (Phase 3 / `M7`), PR #359 (`#297`), [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0057](../adr/0057-widget-vector-icons-without-font-glyphs.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md), [ADR 0135](../adr/0135-pane-maximize-affordances-and-drag-rearrangement.md)

## Requirements

1. **Pane-count boundary (`2..=6`):**
   - Quick-layout presets and inline quick-layout buttons are provided strictly for multi-pane tabs containing **2 to 6 panes**.
   - Single-pane tabs (`1` pane) and tabs with `7` or more panes omit quick-layout buttons from `PaneHoverPill` and treat quick-layout commands as unavailable (Command Palette) and no-ops (`harbor-server`).

2. **Unified semantic preset catalog (adaptive across `2..=6` panes):**
   - **Equalize** (`2..=6` panes): Rebalances split ratios across the existing `PaneNodeDto` tree without changing tree structure or leaf positions. Same-axis split chains are weighted by their same-axis subtree span so sibling panes receive equal `1/K` shares (rather than `0.5 / 0.25 / 0.25`), clamped within `harbor_config::SPLIT_RATIO_MIN..=SPLIT_RATIO_MAX`.
   - **Columns** (`2..=6` panes): Arranges all `N` panes side-by-side in `N` equal-width vertical columns (`1/N` each) following existing preorder (`collect_preorder`).
   - **Rows** (`2..=6` panes): Arranges all `N` panes stacked in `N` equal-height horizontal rows (`1/N` each) following existing preorder (`collect_preorder`).
   - **Grid** (`4..=6` panes): Arranges all `N` panes into a balanced 2-row tiled grid in existing preorder (left-to-right, top-to-bottom):
     - `4` panes: `2×2` (top row 2 equal columns, bottom row 2 equal columns).
     - `5` panes: `3 + 2` (top row 3 equal columns, bottom row 2 equal columns).
     - `6` panes: `3×2` (top row 3 equal columns, bottom row 3 equal columns).
   - **Main + Stack** (`3..=6` panes): Horizontal root split placing a single Main pane on the left and the remaining `N - 1` panes stacked vertically in equal-height rows on the right. *(Explicit assumption: default Main/Stack split ratio is `0.60 / 0.40`, clamped within `harbor_config::SPLIT_RATIO_MIN..=SPLIT_RATIO_MAX`.)*

3. **Pane ordering and anchor semantics:**
   - **Main + Stack** places the anchor pane in the Main (left) slot: the clicked pill's pane when invoked from `PaneHoverPill`, or the tab's `focused_pane` when invoked from the Command Palette or a keybinding. The remaining `N - 1` panes retain existing preorder (`collect_preorder`) top-to-bottom in the right Stack.
   - **Columns**, **Rows**, and **Grid** strictly preserve existing preorder (`collect_preorder`) without promoting the anchor/focused pane.
   - **Equalize** strictly preserves existing tree structure and leaf positions, modifying split ratios only.

4. **Server-authoritative execution and workspace invariants:**
   - All layout-preset mutations execute authoritatively in `harbor-server` (`crates/harbor-server/src/workspace/pane_tree.rs` and `topology.rs`) over `harbor-ipc` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
   - Existing `ServerPane` entries, `SessionIdDto` identities, and live PTYs are preserved without restarting shells.
   - Active `focused_pane` is preserved unchanged.
   - Invoking any valid quick-layout preset on a maximized `2..=6` pane tab auto-restores (`maximized_pane = None`) first and then applies the preset (consistent with [ADR 0135](../adr/0135-pane-maximize-affordances-and-drag-rearrangement.md)).
   - `broadcast_input` state is preserved on unmaximized `2..=6` pane tabs ([ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)).
   - Every mutation that changes the tree or clears `maximized_pane` invokes `mark_workspace_state_dirty` for opt-in Workspace Session Persistence ([ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md)) and broadcasts `WorkspaceTopologyChanged`.

5. **Inline quick-layout controls inside expanded `PaneHoverPill`:**
   - Render quick-layout `IconButton`s directly inside the expanded top-center liquid-glass `PaneHoverPill` (`crates/harbor-app-ui/src/workspace/pane_overlays.rs`), separated by a subtle divider from the existing **Maximize** and **Close** buttons.
   - Visible inline layout buttons adapt to the active tab's pane count:
     - `2` panes: `Equalize`, `Columns`, `Rows`
     - `3` panes: `Equalize`, `Columns`, `Rows`, `Main + Stack`
     - `4–6` panes: `Equalize`, `Columns`, `Rows`, `Grid`, `Main + Stack`
     - `7+` panes: no quick-layout buttons or separator (Maximize + Close only)
   - **Narrow-pane protection:** When a pane's allocated logical width is insufficient to fit the expanded pill with inline quick-layout buttons, divider, and horizontal margins, hide the inline quick-layout buttons and divider so **Maximize** and **Close** remain unobstructed and unclipped.
   - Compose using `harbor_widget::view!` ([ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)), `GlassAppearance` with appearance/accessibility tokens ([ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)), precompiled `LucideIcon` SDF vector icons ([ADR 0057](../adr/0057-widget-vector-icons-without-font-glyphs.md)), and runtime-driven animation honoring `Theme.reduced_motion` ([ADR 0130](../adr/0130-widget-runtime-driven-animation-api.md)).
   - Compatible with `high-contrast`, `reduced_transparency`, and `reduced_motion`.

6. **Commands, Command Palette, keybindings, and IPC protocol:**
   - Expose 5 palette-visible commands (unbound by default, configurable via `[keybindings.*]` per [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), availability enforced per [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md)):
     - `app.equalize-panes` ("Equalize pane splits") — available for `2..=6` panes (including maximized tabs via auto-restore)
     - `app.layout-panes-columns` ("Layout panes: Columns") — available for `2..=6` panes
     - `app.layout-panes-rows` ("Layout panes: Rows") — available for `2..=6` panes
     - `app.layout-panes-grid` ("Layout panes: Grid") — available for `4..=6` panes
     - `app.layout-panes-main-stack` ("Layout panes: Main and stack") — available for `3..=6` panes
     *(Explicit assumption: exact `app.*` command IDs and display labels above.)*
   - Extend `PaneActionDto` in `crates/harbor-ipc/src/protocol/session.rs` with a preset action (e.g. `ApplyLayoutPreset { preset: PaneLayoutPresetDto, anchor_pane: Option<PaneIdDto> }`) and bump `harbor_ipc::PROTOCOL_VERSION` from `21` to `22` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).

## Solution

1. **IPC protocol (`crates/harbor-ipc/src/lib.rs`, `protocol/session.rs`):**
   - Add `PaneLayoutPresetDto` (`Equalize`, `Columns`, `Rows`, `Grid`, `MainStack`) and `PaneActionDto::ApplyLayoutPreset { preset, anchor_pane }`.
   - Bump `PROTOCOL_VERSION` from `21` to `22`.

2. **Server pane-tree transformations (`crates/harbor-server/src/workspace/pane_tree.rs`, `topology.rs`):**
   - Add pure `apply_layout_preset(tree, preset, anchor_pane) -> Option<PaneNodeDto>` (plus equal-share chained-split builder and same-axis span rebalance helpers for `Equalize`).
   - Validate pane count (`2..=6` overall; `3..=6` for `MainStack`; `4..=6` for `Grid`); reject invalid counts as no-ops.
   - For `MainStack`, select `anchor_pane` when present in the tab, otherwise `focused_pane`, placing it in the left slot with the remaining leaves in `collect_preorder` order in the right vertical stack.
   - Preserve existing `ServerPane` / `SessionIdDto` entries and `focused_pane`; auto-restore `maximized_pane = None` before applying; preserve `broadcast_input`; call `mark_workspace_state_dirty` and broadcast `WorkspaceTopologyChanged`.

3. **Commands & availability (`crates/harbor-app/src/command.rs`, `command/registry.rs`, `src/remote_session/convert.rs`):**
   - Add preset variant(s) to `PaneCommand` carrying `Option<PaneBinding>` / `Option<PaneId>` for pill-anchored invocation (`None` for palette/keybinding invocation using focused pane).
   - Register the 5 palette-visible commands with unbound defaults and pane-count-scoped availability policies (allowing maximized `2..=6` pane tabs via auto-restore, disabling on `1` pane, `7+` panes, or insufficient pane count for `Grid`/`MainStack`).
   - Map `PaneCommand` layout-preset invocations to `PaneActionDto::ApplyLayoutPreset`.

4. **Inline hover-pill UI & icons (`crates/harbor-widget/src/icon.rs`, `crates/harbor-app-ui/src/workspace.rs`, `workspace/pane_overlays.rs`):**
   - Add any needed precompiled `LucideIcon` SDF vector icons (`crates/harbor-widget/src/icon.rs` and bundled `assets/lucide/` SVGs) for the preset buttons, reusing existing icons where clear.
   - Pass the active tab's pane count and allocated pane width (or responsive threshold check) into `PaneHoverPill`.
   - Render the applicable inline quick-layout `IconButton`s, subtle vertical separator, and existing **Maximize** / **Close** buttons inside the expanded `PaneHoverPill` using `view!`, `GlassAppearance`, and `PANE_PILL_TRANSITION`. Omit the layout buttons and separator on `7+` pane tabs or narrow panes that cannot fit them cleanly.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Preset wire action | `crates/harbor-app` / `src/remote_session/convert.rs` → `harbor-ipc` → `crates/harbor-server/src/workspace/topology.rs` | `PaneActionDto::ApplyLayoutPreset { preset, anchor_pane }` on `PROTOCOL_VERSION = 22` | Authoritative server validation (`2..=6` & preset-specific counts), maximized auto-restore, preserved sessions/focus/`broadcast_input`, dirty-state persistence, and `WorkspaceTopologyChanged` |
| Pure tree layout engine | `topology.rs` → `pane_tree.rs` | Existing `PaneNodeDto`, `PaneLayoutPresetDto`, optional anchor `PaneIdDto` | New `PaneNodeDto` with equal `1/K` ratios (or `0.60 / 0.40` Main + Stack) clamped to `SPLIT_RATIO_MIN..=SPLIT_RATIO_MAX`, preserving all leaf `(PaneIdDto, SessionIdDto)` pairs |
| Command registry & availability | `harbor-app/src/command{,/registry}.rs` → Command Palette / keybindings | Active tab pane count (independent of maximized state) | 5 unbound, remappable, palette-visible commands gated to valid pane counts (`2..=6`, `3..=6`, `4..=6`) |
| Pill responsive UI | `harbor-app-ui/src/workspace.rs` → `PaneHoverPill` | `PaneBinding`, active tab `pane_count`, allocated pane width, `ResolvedAppearance`, `Theme.reduced_motion` | Inline preset `IconButton`s + divider + Maximize/Close inside expanded pill; hides layout buttons + divider on `7+` panes or narrow panes while preserving glass/accessibility fallbacks |

## End-to-End Tests

### Equalize rebalances nested and chained same-axis splits without reordering panes
- **Given:** A multi-pane tab (`2..=6` panes) with skewed ratios and chained same-axis splits (e.g., 3 columns split sequentially as `0.5` and `0.5`, yielding `0.5 / 0.25 / 0.25`).
- **When:** The user triggers `app.equalize-panes` from the hover pill or Command Palette.
- **Then:** Tree structure and leaf positions are unchanged, every sibling pane along the same axis receives an equal share (`~1/3` each, clamped to config bounds), all sessions/PTYs and `focused_pane` remain intact, and `WorkspaceTopologyChanged` is broadcast.

### Columns, Rows, and Grid preserve preorder across 2–6 panes
- **Given:** Tabs with 2, 3, 4, 5, and 6 panes arranged in arbitrary nested trees.
- **When:** The user applies `Columns` (2–6), `Rows` (2–6), or `Grid` (4: `2×2`, 5: `3+2`, 6: `3×2`).
- **Then:** Resulting pane rectangles match equal column/row/grid proportions in original `collect_preorder` order, with all live sessions and `focused_pane` preserved.

### Main + Stack promotes the clicked pill pane or focused pane into the Main slot
- **Given:** A 4-pane tab where pane `P2` is focused and the user hovers `P3`'s pill.
- **When:** The user clicks **Main + Stack** inside `P3`'s expanded pill (vs. invoking `app.layout-panes-main-stack` from the Command Palette).
- **Then:** From `P3`'s pill, `P3` becomes the left Main pane (`0.60` width) and `[P1, P2, P4]` stack vertically on the right (`0.40` width, equal heights); from the Command Palette, `P2` becomes Main and `[P1, P3, P4]` stack on the right; `focused_pane` remains `P2` in both cases.

### Maximized auto-restore and broadcast preservation
- **Given:** A 4-pane tab that is maximized on pane `P1` (or unmaximized with `broadcast_input = true`).
- **When:** The user invokes a valid quick-layout preset.
- **Then:** A maximized tab exits maximized state (`maximized_pane = None`) and applies the preset; an unmaximized tab with `broadcast_input = true` keeps `broadcast_input = true` after rearranging.

### Pane count gating (`1` pane, `2–3` panes, `7+` panes)
- **Given:** Tabs with `1`, `2`, `3`, and `7` panes.
- **When:** Inspecting Command Palette availability, `PaneHoverPill` buttons, and direct server `ApplyLayoutPreset` calls.
- **Then:** `1` and `7` pane tabs expose no quick-layout pill buttons, disable all 5 commands in the Command Palette, and treat direct server preset requests as no-ops; `2` panes allow only `Equalize`/`Columns`/`Rows`; `3` panes add `Main + Stack`; `4–6` panes allow all 5 presets.

### Narrow-pane collapse and accessibility modes
- **Given:** A multi-pane tab (`2..=6` panes) where one pane is narrower than the expanded inline layout pill threshold, rendered across `high-contrast`, `reduced_transparency`, and `reduced_motion`.
- **When:** Hovering the narrow pane's top-center pill vs. a wide sibling's pill.
- **Then:** The narrow pane hides quick-layout buttons and the separator so **Maximize** and **Close** remain unobstructed and unclipped; the wide sibling displays all applicable preset buttons; animations snap under `reduced_motion`, and surfaces remain legible under `high-contrast` and `reduced_transparency`.

## Decisions

- **Choice:** Limit quick-layout presets and hover-pill buttons to tabs with `2..=6` panes.
  - **Reason/source:** Confirmed by the user on 2026-12-25 (provide quick-layout options for 2–6 panes and ignore larger counts). Keeps the preset catalog predictable and avoids overcrowded pills on large split trees.
- **Choice:** Use a unified semantic preset catalog (`Equalize`, `Columns`, `Rows`, `Grid` for `4..=6`, `Main + Stack` for `3..=6`) rather than per-count Snap-style templates.
  - **Reason/source:** Confirmed during `/grimoire-refine` on 2026-12-25. Maps cleanly to 5 remappable commands and compact icon buttons.
- **Choice:** Place quick-layout `IconButton`s directly inline inside the expanded `PaneHoverPill` and hide them (plus separator) when the pane is too narrow.
  - **Reason/source:** Confirmed during `/grimoire-refine` on 2026-12-25. Preserves one-click access while protecting **Maximize** and **Close** from clipping on narrow panes.
- **Choice:** Promote the clicked pill's pane (or `focused_pane` from palette/keybinding) to the Main slot for `Main + Stack`; preserve `collect_preorder` for `Columns`, `Rows`, and `Grid`; preserve exact tree topology for `Equalize`.
  - **Reason/source:** Confirmed during `/grimoire-refine` on 2026-12-25. Gives intuitive context-sensitive promotion for Main + Stack while keeping grid/column/row rearrangements predictable.
- **Choice:** Default `Main + Stack` root split ratio to `0.60 / 0.40`.
  - **Reason/source:** Explicit low-risk assumption introduced in this spec (clamped to `harbor_config::SPLIT_RATIO_MIN..=SPLIT_RATIO_MAX`).
- **Choice:** Execute presets authoritatively in `harbor-server`, bump `harbor_ipc::PROTOCOL_VERSION` from `21` to `22`, auto-restore maximized tabs, and mark workspace state dirty.
  - **Reason/source:** Follows [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md), and [ADR 0135](../adr/0135-pane-maximize-affordances-and-drag-rearrangement.md).

## Test Plan

- **Server unit tests (`crates/harbor-server/src/workspace/pane_tree.rs` and `topology.rs` / `tests.rs`):**
  - `Equalize` on 2–6 panes including skewed ratios and chained same-axis splits (verifying true `1/K` distribution and unchanged leaf structure).
  - `Columns` (2–6), `Rows` (2–6), `Grid` (4 `2×2`, 5 `3+2`, 6 `3×2`), and `Main + Stack` (3–6 with explicit anchor vs. `focused_pane` fallback and `0.60 / 0.40` ratio).
  - `1` pane and `7+` pane rejection as no-ops; `Grid` rejected for `2–3` panes; `Main + Stack` rejected for `2` panes.
  - Live session preservation, `focused_pane` preservation, maximized auto-restore, `broadcast_input` preservation, and `mark_workspace_state_dirty` invocation.
- **Command & IPC tests (`crates/harbor-app/src/command.rs`, `crates/harbor-ipc`):**
  - Registry IDs, palette visibility, unbound defaults, `[keybindings.*]` override validation, and pane-count availability matrix (`1`, `2`, `3`, `4–6`, `7+`, maximized vs. unmaximized).
  - Round-trip codec check for `PaneActionDto::ApplyLayoutPreset` on `PROTOCOL_VERSION = 22`.
- **UI interaction & rendering tests (`crates/harbor-app-ui`):**
  - Expanded `PaneHoverPill` shows the right preset buttons per pane count (`2`, `3`, `4–6`, none for `7+`), dispatches pill-anchored `Main + Stack` and other preset commands, hides inline layout buttons + divider on narrow panes, and preserves legibility/behavior under `high-contrast`, `reduced_transparency`, and `reduced_motion`.
- **Local verification gates:**
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - `cargo test --workspace`
  - `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`

## Out of Scope

- Quick-layout presets or hover-pill layout buttons for tabs with `7` or more panes.
- Per-pane-count custom Snap-style layout templates beyond the 5 unified semantic presets.
- Floating secondary layout-picker popover inside `PaneHoverPill` (inline buttons with narrow-pane collapse were selected instead).
- Custom user-defined layout templates in `config.toml`.
- Layout presets affecting the floating scratchpad terminal.
