# Promote Generic Widget Primitives and Composites into `harbor-widget`

**Spec ID:** 0063
**Status:** Implemented
**Date:** 2026-12-18
**Sources:** Conversation refinement (2026-12-18), [ADR 0063](../adr/0063-root-composable-escape-and-quiet-configuration-notices.md), [ADR 0064](../adr/0064-widget-and-application-component-ownership.md), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0080](../adr/0080-unify-child-cardinality-and-replacement-semantics.md), [ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0123](../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md).

## Requirements

All new components and capabilities promoted into `harbor-widget` must remain domain-agnostic per [ADR 0064](../adr/0064-widget-and-application-component-ownership.md) (interpreting no Harbor terminal, session, tab, or product glass types), follow `WithChildren` child cardinality contracts ([ADR 0080](../adr/0080-unify-child-cardinality-and-replacement-semantics.md)) for declarative `harbor_widget::view!` composition ([ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)), and synchronously migrate their existing `harbor-app-ui` / `harbor-app` consumers while removing replaced ad-hoc code.

- **R1 — `ModalBarrier`:** `harbor-widget` provides a generic `ModalBarrier` leaf widget that blocks pointer and pointer-boundary events from reaching underlying content, supports an optional `on_dismiss` callback invoked on pointer down, an optional tint `color` (defaulting to transparent), and configurable wheel/scroll blocking. Existing `ModalPointerBarrier` (`crates/harbor-app-ui/src/appearance.rs`) and `DismissiblePointerBarrier` (`crates/harbor-app-ui/src/group_popup.rs`) are removed and replaced by `ModalBarrier`.
- **R2 — `AnchoredOverlay`:** `harbor-widget` provides a `Portal`-mounted `AnchoredOverlay` positioning content relative to an anchor `Point` or `Rect` with automatic viewport clamping (and optional flip when space on the preferred edge is insufficient) plus optional `ModalBarrier` dismissal on outside click. Context menu positioning in `crates/harbor-app-ui/src/group_popup.rs` migrates off raw `Align(Start, Start)` + `Insets` hardcoding onto `AnchoredOverlay` so menus near right/bottom window edges remain visible inside the viewport.
- **R3 — `Menu` and `MenuItem`:** `harbor-widget` provides domain-agnostic `Menu` and `MenuItem` (plus separator/item composition) supporting a leading icon/check slot, label, optional trailing shortcut/badge slot, disabled and danger/destructive styling via `ControlStyle`, and keyboard navigation (`ArrowUp`/`ArrowDown`/`Home`/`End` to move selection, `Enter`/`Space` to activate, `Escape` to dismiss). `crates/harbor-app-ui/src/group_popup.rs` migrates `render_context_menu` to `Menu` / `MenuItem` and removes `menu_item_button`.
- **R4 — `KeyChord` display formatting and `Keycap` / `ShortcutBadge`:** `harbor-widget` provides standard display-part formatting on `KeyChord` (e.g., `display_parts()`) and lightweight `Keycap` / `ShortcutBadge` presentation widgets styled via configurable decoration/colors. `crates/harbor-app-ui/src/palette.rs` migrates `chord_keys` and `shortcut_badges` to use these primitives.
- **R5 — `Color` sRGB conversion constructors:** `harbor_widget::scene::primitive::Color` provides `from_srgb(r, g, b, a)` and `from_srgb_u8(r, g, b, a)` converting standard sRGB inputs into linear-light `Color` components. `crates/harbor-app-ui/src/workspace.rs` (`root_padding` fallback conversion) and `crates/harbor-app-ui/src/appearance/design_system.rs` migrate to `Color::from_srgb`.
- **R6 — `ModalOverlay`:** `harbor-widget` provides a domain-agnostic `ModalOverlay` shell composing `Portal`, `ModalBarrier`, `FocusScope::modal(true)`, `Align`, `ConstrainedBox`, and optional `Escape` / outside-click dismissal, while accepting any application-provided surface child (such as `GlassPanel`). `modal_dialog_with_appearance` in `crates/harbor-app-ui/src/appearance.rs`, `render_group_editor` in `crates/harbor-app-ui/src/group_popup.rs`, and `palette.rs` migrate to `ModalOverlay`.
- **R7 — `SelectableText`:** `harbor-widget` provides `SelectableText` encapsulating `EditableText::read_only(true)` and internal `TextEditingController` synchronization across rebuilds. `review_line` in `crates/harbor-app-ui/src/quick_save.rs` migrates to `SelectableText`.
- **R8 — `Disclosure` / `Collapsible`:** `harbor-widget` provides a `Disclosure` (or `Collapsible`) widget supporting controlled or uncontrolled open state with customizable header and collapsible body slots. `source_details_section` in `crates/harbor-app-ui/src/quick_save.rs` (and collapsible group header/body composition in `crates/harbor-app-ui/src/tab_rail.rs` where structurally beneficial without altering tab-group state/semantics) migrates to `Disclosure`.
- **R9 — Text wrapping helpers, `VirtualList`, and `LineNumberedTextView`:**
  - `harbor-widget` exposes reusable measured-advance text wrapping/measurement helpers (shared with `TextLabel` rather than duplicating logic).
  - `harbor-widget` provides a generic uniform-item-height `VirtualList` backed by `ScrollController` that lays out and paints only the visible item window plus buffer.
  - `harbor-widget` provides `LineNumberedTextView` built on `VirtualList` with measured-advance soft-wrapping, wrap-cache invalidation on font/metrics changes, right-aligned line-number gutter (blank on continuation rows), optional gutter divider, and alternating row tinting.
  - `crates/harbor-app-ui/src/confirmation/preview.rs` migrates `PreviewContent` to `LineNumberedTextView` (retaining `harbor_terminal::safe_preview_line` escaping in the application layer) while preserving the 2-clip exact GPU budget noted in `crates/harbor-app-ui/src/confirmation.rs` and passing all existing preview tests.
- **R10 — `DragRecognizer` pointer drag gesture helper:** `harbor-widget` provides a generic `DragRecognizer` / pointer-drag gesture helper handling distance-threshold activation, `capture_pointer` / `release_pointer` pairing, move updates, release completion, and `PointerPhase::Cancel` cleanup. `crates/harbor-app-ui/src/tab_rail.rs` (`rail_drag_listener`) and pointer-capture bookkeeping in `crates/harbor-app/src/tab_drag.rs` migrate to `DragRecognizer`, while tab drop targets and dwell hover-to-group domain logic remain in `harbor-app`.
- **R11 — Gap fills on existing primitives (`ControlStyle` / `IconButton`, `Badge`, `FormField`):**
  - `ControlStyle` adds `pressed_backdrop: Option<ControlBackdrop>` (preserving `ControlStyle::validate()` invariants) and `ControlSurface` applies backdrop/hover/pressed feedback across the full control hit box; `IconButton` adds `focusable(bool)` (preserving focusability by default). `crates/harbor-app-ui/src/search_bar.rs`, `palette.rs`, and `quick_save.rs` migrate to `IconButton` and remove `popup_icon_button` / `popup_icon_button_for`.
  - `harbor-widget` provides lightweight composable `Badge` and `FormField` widgets; `command_status_badge` in `tab_rail.rs` migrates to `Badge`, and labeled input/supporting-text blocks in `group_popup.rs` and `quick_save.rs` (`review_field`) migrate to `FormField`.

## Solution

Organize the promoted capabilities inside `crates/harbor-widget` as domain-agnostic primitives, layout/gesture helpers, and composite widgets re-exported through `crates/harbor-widget/src/widgets.rs` and `lib.rs`, keeping all Harbor product glass recipes (`GlassAppearance`, `GlassPanel`), semantic tokens (`ProductTokens`), and application workflows in `harbor-app-ui` and `harbor-app`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Color & KeyChord Primitives | `harbor-widget` (`scene::primitive::Color`, `widgets::shortcut_map::KeyChord`, `Keycap`, `Badge`) → `harbor-app-ui` (`workspace.rs`, `design_system.rs`, `palette.rs`, `tab_rail.rs`) | Finite sRGB channels / `u8` values, valid `KeyChord`, `BoxDecoration` / `Color` | Linear `Color::from_srgb*`, `KeyChord::display_parts()`, composable `Keycap` and `Badge` views |
| Control Backdrop & IconButton | `harbor-widget` (`theme::ControlStyle`, `widgets::control_surface`, `widgets::icon_button`) → `harbor-app-ui` (`search_bar.rs`, `palette.rs`, `quick_save.rs`, `appearance.rs`) | Validated `ControlStyle` (including `pressed_backdrop`), `focusable(bool)` | Full-hitbox backdrop/hover/press rendering on `IconButton` without bespoke `InteractiveRegion` wrappers |
| Overlay, Anchor & Menu Stack | `harbor-widget` (`ModalBarrier`, `AnchoredOverlay`, `ModalOverlay`, `Menu`, `MenuItem`) → `harbor-app-ui` (`appearance.rs`, `group_popup.rs`, `palette.rs`, `confirmation.rs`, `disconnect.rs`, `quick_save.rs`) | Anchor `Point`/`Rect`, `ControlStyle` tokens, application-supplied surface (`GlassPanel`), optional `on_dismiss` | Portal-mounted, viewport-clamped, modal/dismissible overlay shells and keyboard-navigable menus |
| Form, Disclosure & Read-Only Text | `harbor-widget` (`SelectableText`, `Disclosure`, `FormField`) → `harbor-app-ui` (`quick_save.rs`, `group_popup.rs`, `tab_rail.rs`) | Controlled/uncontrolled open state, label/input/supporting views, read-only string | Boilerplate-free selectable text, collapsible sections, and labeled form fields via `view!` |
| Text Wrapping, VirtualList & Preview | `harbor-widget` (`text_label` wrapping helpers, `VirtualList`, `LineNumberedTextView`) → `harbor-app-ui` (`confirmation/preview.rs`, `confirmation.rs`) | `ScrollController`, `Arc<Vec<String>>` (already escaped by app), colors/gutter config | Generic scroll-windowed `VirtualList` and `LineNumberedTextView` preserving exact 2-clip GPU budget |
| Pointer Drag Gesture | `harbor-widget` (`DragRecognizer` / `PointerListener` drag helper) → `harbor-app-ui` (`tab_rail.rs`) & `harbor-app` (`tab_drag.rs`) | Threshold in dp, pointer events, `EventCtx` | Threshold-gated drag lifecycle (`start`/`move`/`end`/`cancel`) with paired `capture_pointer`/`release_pointer`; app retains drop/dwell policy |

## End-to-End Tests

### E1 — `ModalBarrier` & `ModalOverlay` dismiss and focus isolation
- **Given:** A mounted workspace with an active terminal and a modal dialog built on `ModalOverlay` (with `on_dismiss`) wrapping `GlassPanel`.
- **When:** The pointer hovers/clicks outside the dialog bounds or the user presses `Escape`, and separately a workspace shortcut (`Ctrl+T`) is pressed while modal.
- **Then:** Outside clicks invoke `on_dismiss` without passing pointer events or focus to underlying panes, `Escape` dismisses if configured, and workspace shortcuts remain blocked while open.

### E2 — `AnchoredOverlay` + `Menu` / `MenuItem` edge clamping and keyboard navigation
- **Given:** A group context menu anchored near the bottom-right corner of the viewport using `AnchoredOverlay` + `Menu` / `MenuItem`.
- **When:** The menu mounts, the user presses `ArrowDown` / `ArrowUp` / `End` / `Home` skipping disabled items, and presses `Enter` (or `Escape`).
- **Then:** The menu frame stays wholly inside viewport bounds without clipping, keyboard navigation updates highlighted item state and activates the focused item on `Enter` (or dismisses on `Escape`), and clicking outside dismisses cleanly.

### E3 — `IconButton` glass hover/pressed feedback via `ControlStyle::pressed_backdrop`
- **Given:** Search bar and command palette icon buttons migrated from `popup_icon_button_for` to `IconButton` with `focusable(false)` and `ControlStyle` backdrops.
- **When:** The pointer enters, presses, cancels, and clicks the icon button, and `Tab` traversal runs in the parent scope.
- **Then:** Full hit-box hover and pressed glass backdrop primitives emit cleanly without taking keyboard focus on `Tab`.

### E4 — `VirtualList` + `LineNumberedTextView` confirmation preview with 2-clip GPU budget
- **Given:** A confirmation overlay displaying 40+ long escaped lines via `LineNumberedTextView` inside `ScrollView` and `GlassPanel`.
- **When:** Layout, font geometry updates (`prepare_text_geometry`), wheel scrolling, and keyboard `ArrowDown`/`PageDown` run at multiple DPI scales and narrow viewports.
- **Then:** Only visible rows (plus buffer) emit primitives, wrapped continuation rows omit gutter numbers, wrap cache invalidates on glyph advance changes, and the render tree stays within the 2-clip exact GPU budget (`GlassPanel` + `ScrollView`).

### E5 — `SelectableText`, `Disclosure`, and `FormField` interactive flows
- **Given:** `QuickSave` review and `GroupEditor` mounted with `SelectableText`, `Disclosure`, and `FormField`.
- **When:** The user selects/copies text in `SelectableText`, toggles `Disclosure` to reveal source details, and edits fields inside `FormField`.
- **Then:** `SelectableText` syncs updated text values while staying read-only, `Disclosure` shows/hides body content cleanly, and `FormField` keeps label-field spacing and focus order intact.

### E6 — `DragRecognizer` vertical tab drag and cancellation
- **Given:** `tab_rail` mounted with multiple tabs and groups using `DragRecognizer` paired with `TabDragController` domain evaluation.
- **When:** The user presses a tab row, moves below threshold (release), then starts another drag past threshold, moves over a target, and triggers `Escape` or `PointerPhase::Cancel`.
- **Then:** Sub-threshold movement never triggers drag capture; threshold-crossing captures the pointer once and releases cleanly on drop or cancel without leaking capture state.

## Decisions

- **Choice:** Use a `Spec → Slice` workflow and synchronously migrate all existing `harbor-app-ui` / `harbor-app` consumers as part of promoting each widget capability.
  - **Reason/source:** User direction during `grimoire-refine` (2026-12-18); prevents parallel legacy wrappers (`ModalPointerBarrier`, `DismissiblePointerBarrier`, `popup_icon_button_for`, `PreviewContent`) from drifting or remaining dead code.
- **Choice:** Implement a uniform-item-height `VirtualList` in `harbor-widget` and build `LineNumberedTextView` on top of it, sharing measured-advance wrapping helpers with `TextLabel`.
  - **Reason/source:** User selection during `grimoire-refine` (2026-12-18) to obtain a reusable scrollable virtualization primitive alongside the line-numbered preview widget without duplicating glyph-advance wrapping logic.
- **Choice:** Extend `ControlStyle` with `pressed_backdrop` and full hit-box backdrop coverage in `ControlSurface`, plus `IconButton::focusable(bool)`, replacing `popup_icon_button_for`.
  - **Reason/source:** User selection during `grimoire-refine` (2026-12-18); eliminates the workaround in `crates/harbor-app-ui/src/search_bar.rs` where `IconButton` was bypassed to get full-bounds hover/press glass material and `focusable(false)`.

### Explicit Assumptions (Reversible Implementation Details)
- *Assumption:* `Menu` defaults to `ArrowUp`/`ArrowDown`/`Home`/`End`, `Enter`/`Space`, and `Escape` key bindings unless overridden by surrounding handlers.
- *Assumption:* `DragRecognizer` accepts a configurable distance threshold in logical pixels (defaulting to a small positive value such as `6.0` dp matching `TAB_DRAG_THRESHOLD_DP`).
- *Assumption:* `VirtualList` v1 requires uniform/fixed item heights (`item_height` / metric callback) so offset-to-index slicing is $O(1)$ and compatible with `LineNumberedTextView` and `ScrollController`.

## Test Plan

- **`harbor-widget` unit & mounted runtime tests:** Verify `Color::from_srgb*`, `KeyChord::display_parts()`, `Keycap`, `Badge`, `ModalBarrier`, `AnchoredOverlay` edge clamping/flipping, `ModalOverlay`, `Menu`/`MenuItem` keyboard nav, `ControlStyle::pressed_backdrop` validation & painting, `IconButton::focusable`, `SelectableText`, `Disclosure`, `FormField`, `VirtualList` window slicing, `LineNumberedTextView` wrapping/gutter/cache invalidation, and `DragRecognizer` threshold/capture/cancel state transitions.
- **`harbor-app-ui` & `harbor-app` regression tests:** Run full `harbor-app-ui` workspace tests (`confirmation`, `palette`, `quick_save`, `search`, `tab_groups`, `tabs`, `popups`, `notifications`) and `harbor-app` tests (`tab_drag`).
- **GPU & Quick Verification:** Run `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`, `pwsh -NoProfile -File scripts/dev/check_quick.ps1`, and `python scripts/docs/check_examples.py --include-readmes` if public widget doctests/examples change.

## Out of Scope

- Promoting `GlassAppearance`, `GlassPanel`, or `ProductTokens` into `harbor-widget` ([ADR 0064](../adr/0064-widget-and-application-component-ownership.md), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md)).
- Promoting domain-specific overlays (`CommandPalette`, `ConfirmationOverlay`, `QuickSave`, `SearchBar`, `Disconnect`) or `TabDragController` drop-target / hover-merge business logic.
- Variable-height item measurement in `VirtualList` v1.
- Extracting `PopupSlot` into `harbor-widget` (only one application consumer exists today).

## Future Evolution

- Variable-height / estimated-height item support in `VirtualList` if future UI surfaces (e.g., rich diff/log viewers or collapsible variable-height lists) require non-uniform rows.
- Generic `ExclusiveSlot<T>` lifetime/generation coordinator if a second independent non-Harbor consumer needs single-slot popup exclusivity.
