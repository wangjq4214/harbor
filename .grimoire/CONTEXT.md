# Context

Project-specific domain concepts, domain boundaries, and terminology. Code-derivable module relationships belong in source code and `grimoire-map`; user documentation lives in `docs/`. Linked ADRs preserve architectural rationale.

## Domain Index

| Domain | File | Entry Count |
| --- | --- | ---: |
| Terminal Protocol | [CONTEXT-terminal-protocol.md](./CONTEXT-terminal-protocol.md) | 15 |

## Widget & Desktop Architecture

### Harbor Widget Runtime
- **Definition:** Declarative Rust/wgpu UI runtime (`harbor-widget`) executing pull-based `Signal` reactivity, `View` -> `Fiber` reconciliation, layout, and retained GPU `SceneGraph` / `SceneDelta` encoding behind a three-tier public API (`prelude`/`style`/`state`/`widgets`, `ext`, and `runtime`/`effects`/`winit`; [ADR 0140](./adr/0140-harbor-widget-layered-external-api-design.md)).
- **Synonyms:** Widget Runtime, Runtime

### Widget Animation
- **Definition:** Runtime-driven declarative animation mechanism in `harbor-widget` providing non-linear easing curves, spring physics, mid-flight retargeting, and exit-transition presence driven by `Runtime::update(now)` ([ADR 0130](./adr/0130-widget-runtime-driven-animation-api.md)).
- **Constraints:** Requests `ControlFlowEffect::Poll` only while animations are active and settles to `Wait` at rest; snaps immediately when `Theme.reduced_motion` is enabled.

### Reusable Widget Component
- **Definition:** A `harbor-widget` UI primitive meaningful in a non-terminal application without interpreting Harbor business types ([ADR 0064](./adr/0064-widget-and-application-component-ownership.md)).
- **Constraints:** Consumer count and icon names do not determine ownership; product composition, command meaning, and business policy remain application-owned.

### Widget Child Contract
- **Definition:** Component-owned child cardinality classification: `Leaf` (no attachable slot; child block fails compilation), `SingleChild` (0-1 child), and `MultiChild` (ordered 0+ children) ([ADR 0080](./adr/0080-unify-child-cardinality-and-replacement-semantics.md)).
- **Constraints:** Setters and `view!` child blocks replace existing content (empty clears), while `push_child`/`extend_children` append; dynamic cardinality violations return `ChildConstructionError` in handwritten builders and panic at construction in `view!`.

### Opt-In Widget Hit Testing
- **Definition:** Pointer hit-testing policy in `harbor-widget` where `AnyView::hit_test` defaults to `false` and `IgnorePointer` (`AnyView::ignores_pointer`) excludes a decorative subtree (and any portals under it) from hit-testing.
- **Constraints:** Pure layout and decorative containers (`SizedBox`, `Padding`, `Row`, `Column`, `Flex`, `Stack`, `OverflowBox`, `DecoratedBox`, `Icon`, `TextLabel`, etc.) never intercept clicks on siblings behind them in a `Stack`; interactive or pointer-blocking views (`InteractiveRegion`, `MouseRegion`, `PointerListener`, `ScrollView`, `ExternalSurface`, `PrimitiveLeaf`, and controls) explicitly opt in via `rect.contains(point)`; modal/floating panel surfaces (such as `GlassPanel`) wrap their card in `PointerListener` so interior clicks do not fall through to a `ModalBarrier`.

### Widget View Macro
- **Definition:** Default declarative Rust-expression `view!` macro for application UI composition (`;`, `expression => { children }`, `for`/`if`/`match`; no `cx` parameter) ([ADR 0079](./adr/0079-defer-root-construction-and-unify-content-slot-boundaries.md), [ADR 0116](./adr/0116-prefer-view-macro-for-application-ui-composition.md)).
- **Synonyms:** view! DSL
- **Constraints:** Every position (root, child, and content slot) supplies a deferred `IntoChildView` description, with root Fibers allocated at the Runtime top level.

### Native Glass Material
- **Definition:** Native Rust/wgpu adaptation of Glass-HQ/liquid-glass over in-window content (`BackdropFilter` / Liquid Glass engine), evolving from the initial static blur/refraction/rim port to a QuartzCore-modeled shared Mipmap blur pyramid, continuous-curvature corners (Squircle), interpolable `GlassRecipe`s (`Regular`, `Clear`, `Lens`, `Knob`, `Thumb`), multi-shape SDF melting (`GlassGroup`), directional `ProgressiveBlur`, async local luminance `Auto Tone`, layout-neutral 2D visual `Transform` / `uContent` lens capture, and spring/gesture physics (`Flex`, `Drift`, `Lens`, `Morph`) ([ADR 0070](./adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0146](./adr/0146-full-native-liquid-glass-engine-and-compositing.md), [ADR 0147](./adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)).
- **Constraints:** Floating overlays use unified native Liquid Glass without nested glass on hardware GPUs, while persistent docked Tab Rail (`Expanded` and `Compact`) keeps a flat chrome surface over host Acrylic with `0` outer panel glass, `0` `ProgressiveBlur`, and at most `1` `12 dp` `Clear` sliding selection capsule (suppressed while `CompactFlyout` is mounted); degrades to zero-pass opaque solid surfaces (`0` offscreen backdrop VRAM) under WARP, `reduced_transparency`, or `HighContrast`; foreground terminal glyphs and hit testing remain sharp; application presets (`GlassAppearance`) and per-panel overrides stay code-level in `harbor-app-ui`, never exposed in `config.toml`.

### Portal
- **Definition:** Root-composable `harbor-widget` escape presenting declared content in a root-level overlay outside its parent's layout and clipping without consuming terminal space ([ADR 0063](./adr/0063-root-composable-escape-and-quiet-configuration-notices.md)).
- **Synonyms:** Escape component

### Notification Presentation
- **Definition:** Non-modal floating notice rendered via `NotificationCard` in a root `Portal` ([ADR 0063](./adr/0063-root-composable-escape-and-quiet-configuration-notices.md), [ADR 0064](./adr/0064-widget-and-application-component-ownership.md)).
- **Constraints:** Top-right placement without focus theft, quiet suppression of absent-file/routine reloads, deduplication, and 3-second auto-expiry for all floating notices including errors.

### Runtime Host
- **Definition:** Native hosting boundary split between reusable `Winit Adapter` infrastructure (`harbor-widget::winit`) and `Application Business Host` event-loop, multi-window, and fatal/exit policy ([ADR 0088](./adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md)).
- **Synonyms:** Native Widget Host

### Winit Adapter
- **Definition:** Feature-gated `harbor-widget::winit` adapter owning per-window creation, `Surface` and `Runtime` lifetimes, generic wgpu initialization, `host_deadline` scheduling, presentation, shared GPU fatal fault reporting, and optional dev-only HMR root replacement ([ADR 0088](./adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md)).

### Application Business Host
- **Definition:** The `harbor` binary host layer coordinating `EventLoop`/`ApplicationHandler`, IPC client lifecycle, host effects (clipboard, hyperlinks, confirmation input gate), and fatal/exit decisions.
- **Synonyms:** Application Host, App

### Application UI Composition
- **Definition:** Presentation layer in reloadable `harbor-app-ui` and `harbor-app` owning workspace, tab rail, command palette, search bar, notifications, confirmation overlays, and `GlassAppearance` presets ([ADR 0064](./adr/0064-widget-and-application-component-ownership.md), [ADR 0113](./adr/0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md)).
- **Constraints:** Multi-layer or dynamic UI trees default to `view!` ([ADR 0116](./adr/0116-prefer-view-macro-for-application-ui-composition.md)).

### Application-Layer Widget Hot Reload
- **Definition:** Strictly dev-only Windows `cdylib` hot reload in `harbor-widget::winit` and `harbor-app-ui` (with optional `harbor-dev-dylib` linking) swapping UI presentation roots while keeping host and server state intact ([ADR 0113](./adr/0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md), [ADR 0114](./adr/0114-dev-live-widget-protocol-roadmap.md)).
- **Synonyms:** Widget HMR, UI hot reload
- **Constraints:** Release builds must remain statically linked and completely free of HMR and dev live-protocol listeners.

### Desktop Pointer Cursor Policy
- **Definition:** Pointer shape policy selecting cursors by interaction meaning rather than clickability.
- **Constraints:** Ordinary buttons, tabs, and menu items keep the default arrow; hyperlinks use the hand pointer; text editors use I-beam; dividers use resize cursors.

### In-Window Confirmation Overlay
- **Definition:** Main-window native liquid-glass overlay participating in `PopupSlot` single-slot exclusivity for multiline paste, OSC 52 clipboard-write, OSC 7577 resume, update, and pinned-tab close (`ClosePinnedTab`) confirmation without spawning a secondary OS window ([ADR 0077](./adr/0077-extensible-exclusive-application-popups.md), [ADR 0111](./adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0155](./adr/0155-tab-manual-rename-preset-color-tags-and-pinned-close-protection.md)).
- **Synonyms:** Confirmation Overlay

### Confirmation Input Gate
- **Definition:** Application-owned modal gate (`FocusScope::modal(true)`) blocking workspace shortcuts, terminal PTY keyboard input, and new paste/OSC 52 requests while an `In-Window Confirmation Overlay` is active ([ADR 0111](./adr/0111-in-window-liquid-glass-confirmation-overlay.md)).

### Windows Acrylic Backdrop
- **Definition:** Four-tier host/compositor backdrop chain behind the main window (WASDK `DesktopAcrylicController` -> DWM `DWMSBT_TRANSIENTWINDOW` -> `AccentPolicy` -> opaque `#1E1E1E` fallback), independent of terminal palette and tint ([ADR 0026](./adr/0026-unified-window-backdrop-tint-chain.md)).
- **Constraints:** Unavailable backdrop forces both the window base and terminal background opaque.

### Dual Composition Target Stack
- **Definition:** WASDK-only same-HWND composition stack pairing a lower `topmost=false` `DesktopWindowTarget` for acrylic with an upper `topmost=true` classic DirectComposition target for transparent wgpu ([ADR 0028](./adr/0028-dual-composition-target-stack.md)).

## Terminal Domain

### Terminal
- **Definition:** GPU-independent engine/session abstraction (`harbor-terminal`) owning screen state, VT parsing, input, selection, timing, and PTY I/O ([ADR 0045](./adr/0045-gpu-independent-terminal-core-boundary.md)).
- **Constraints:** A separate wgpu renderer consumes row-shared incremental snapshots validated by mutation revision and exact snapshot identity; reading a snapshot never acknowledges damage ([ADR 0094](./adr/0094-mutation-revisions-and-incremental-terminal-updates.md)).

### ExternalSurface
- **Definition:** Widget escape emitting `Primitive::External` + `ExternalDrawId` and registering draw/input/scheduling handlers via `BuildCx`.
- **Synonyms:** External Draw Widget
- **Constraints:** Direct pointer focus forwards keyboard input including Tab without participating in Tab/Shift+Tab focus traversal.

### Terminal Widget Bridge
- **Definition:** Application component adapting `harbor-widget` rendering and input into terminal boundary types while embedding `Terminal` through `ExternalSurface`.

### Shared Terminal Render Resources
- **Definition:** Per-window frontend render resource bundle sharing `FontBook` (with a shared D3D11 WARP + Direct2D offscreen presenter), dynamic power-of-two `GlyphAtlas` / `ColorAtlas` textures, `wgpu::RenderPipeline`s, CPU staging scratch, and a window-wide Kitty image VRAM LRU budget across all panes, paired with active-tab-only lazy GPU pane lifecycle ([ADR 0125](./adr/0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md)).

### Emoji Sequence Presentation
- **Definition:** DirectWrite whole-unit sequence shaping and Direct2D offscreen color tiles feeding a bounded wgpu color atlas while keeping ordinary monospace text on the R8 path ([ADR 0054](./adr/0054-color-emoji-offscreen-presentation.md)).
- **Constraints:** Uniform fitting/clipping never alters model width or copied text; right-edge two-cell promotion wraps even when DECAWM is disabled ([ADR 0105](./adr/0105-two-cell-sequence-promotion-wraps-with-decawm-disabled.md)).

### Nerd Font Icon Presentation
- **Definition:** Official Nerd Fonts collection glyphs rendered at natural size and proportions for the current font and DPI, overflowing logical cells visually rather than clipping ([ADR 0093](./adr/0093-natural-overflow-nerd-font-icons.md)).
- **Constraints:** Visual overflow is accepted rather than altering logical columns, text, wrapping, or selection.

### Screen Resize
- **Definition:** Buffer-specific resize separating primary/scrollback logical reflow from alternate-screen rectangular resize ([ADR 0042](./adr/0042-content-anchors-and-buffer-specific-resize.md)), subject to the Windows ConPTY live-primary geometry exception under `Reflow` ([ADR 0052](./adr/0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md)).

### Reflow
- **Definition:** Re-wrapping of primary logical lines (minimum 2 columns) recomputing soft-wrap markers and projections.
- **Constraints:** History/non-ConPTY reflow trims only ordinary default-style, unprotected, non-hyperlinked trailing spaces not needed by live/saved cursors ([ADR 0046](./adr/0046-trim-ordinary-trailing-spaces-during-primary-reflow.md)); Windows ConPTY live-primary follows producer text/cursor geometry and clips overflowing style-only tails while preserving `wrapForced` prefixes and `PreserveLiveTop` ([ADR 0052](./adr/0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md)).

### Meaningful Blank
- **Definition:** Retained logical blank content (printed spaces, styled/decorated or hyperlinked blanks) distinct from unwritten capacity and generated wide-cell padding ([ADR 0042](./adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0051](./adr/0051-modern-sgr-decoration-and-blank-retention-policy.md)).
- **Constraints:** Default-style erase leaves capacity while styled erase leaves meaningful blanks.

### Content Anchor
- **Definition:** Durable logical position `(logical line identity, logical offset, affinity)` for selections, review viewport, and cursors; physical `(generation, column)` is only a derived projection ([ADR 0042](./adr/0042-content-anchors-and-buffer-specific-resize.md)).

### Reflow Capacity Eviction
- **Definition:** Oldest-first eviction enforcing dual independent per-session primary-history ceilings: physical rows (default `4000`, max `16000`) and retained UTF-8 source bytes (default `4 MiB`, max `16 MiB`), plus a fixed `1024`-byte protective cap per text unit across primary and alternate viewports ([ADR 0073](./adr/0073-session-history-accounting-and-text-unit-overflow.md), [ADR 0075](./adr/0075-calibrated-history-and-text-unit-limits.md)).

### Transactional Terminal Resize
- **Definition:** Atomic resize protocol acquiring `PTY Resize Barrier`, parsing pre-ACK bytes under old geometry, preparing detached buffers/mappings, resizing the PTY, and committing via allocation-free swap (retaining prior geometry or entering explicit fault recovery on failure).
- **Constraints:** Multi-tab allocation resize uses bounded, active-priority, fair cross-tab scheduling ([ADR 0096](./adr/0096-bounded-multi-tab-resize-scheduling.md)).

### PTY Resize Barrier
- **Definition:** Interruptible epoch-qualified reader acknowledgement emitted after publishing every completed pre-barrier read exactly once, acquired via nonblocking event-driven shared reader dispatch without holding a `Terminal` lock ([ADR 0095](./adr/0095-event-driven-resize-barrier-and-shared-reader-dispatch.md)).

### Synchronized Output Mode
- **Definition:** DEC private mode `?2026` batching terminal output via a saturating session-owned nesting counter while forcing presentation every 100 ms in the Runtime scheduler ([ADR 0022](./adr/0022-synchronized-output-presentation-recovery.md)).
- **Constraints:** `RIS` and session-close clear the counter; `DECSTR` preserves it.

### Asynchronous PTY Writer
- **Definition:** Dedicated `harbor-terminal-writer` thread paired with a dual-bounded `PtyWriteQueue` (`1 MiB` total payload bytes and `256` items) and `64 KiB` Windows ConPTY anonymous pipes so PTY writes never block the `Harbor Server` event loop ([ADR 0149](./adr/0149-async-bounded-pty-writer-and-conpty-pipe-buffers.md)).
- **Constraints:** Trailing VT `MouseMove` reports coalesce in-place and drop silently (`Ok(false)`) when saturated without dropping button/wheel events; normal inputs return `PtyWriteError::Backpressure` plus rate-limited (`1 s`) warning logs without retiring sessions; session teardown closes the queue and cancels blocked `WriteFile` calls via `CancelSynchronousIo` off the event loop.

## Configuration, Profiles & Client-Server Architecture

### TOML User Settings
- **Definition:** User preferences loaded from `~/.harbor/config.toml` unless `Portable Distribution Mode` is active ([ADR 0059](./adr/0059-atomic-manual-reload-and-terminal-only-fonts.md)).
- **Constraints:** Startup uses defaults/independent field fallback and whole-palette fallback; live reload requires strict complete-candidate acceptance.

### Portable Distribution Mode
- **Definition:** Windows ZIP mode selected by a `harbor.portable` marker beside `harbor.exe` ([ADR 0057](./adr/0057-windows-installation-and-portable-isolation.md), [ADR 0110](./adr/0110-last-recognized-agent-launch-with-original-arguments.md)).
- **Synonyms:** full portable mode
- **Constraints:** Reads `config.toml` beside the executable and never reads or writes `~/.harbor/config.toml` automatically (explicit Quick Save targets only the portable file); release logs remain in `~/.harbor/` ([ADR 0113](./adr/0113-diagnostics-crash-reporting-and-release-readiness.md)).

### Terminal Font Policy
- **Definition:** Font configuration split between top-level `[font]` (terminal grid: `family`, `size` `6-144` logical dp defaulting to `16.0`, ordered `fallback`) and `[font.ui]` (widget/chrome: `family` defaulting to OS system UI font, `size` `8-32` logical dp defaulting to `14.0`, ordered `fallback`) ([ADR 0059](./adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0142](./adr/0142-independent-terminal-and-ui-font-fallback-chains.md), [ADR 0150](./adr/0150-dpi-aware-terminal-font-and-geometry-scaling.md)).
- **Constraints:** Both surfaces keep isolated `FontBook` instances resolving `primary -> fallback[] -> DirectWrite system fallback` and support atomic live reload without restarting shells or clearing buffers; unavailable families emit warnings and fall through while syntax/range errors reject reload atomically; terminal fonts, `1.0` dp runtime zoom, `TEXT_PADDING`, and scrollbar geometry scale dynamically with window `scale_factor` (capped at `512.0` px raster size) without mutating existing `config.toml` files.

### Terminal Cursor Policy
- **Definition:** Independent top-level `[cursor]` table governing terminal cursor defaults (`shape`: `block`/`underline`/`bar`, `blink`: `bool`, `unfocused`: `hidden`/`hollow`, defaulting to `block`, `true`, `hidden`) ([ADR 0145](./adr/0145-configurable-terminal-cursor-style-and-decscusr-baseline.md)).
- **Constraints:** Kept separate from chrome-only `[appearance]`. Uses a baseline-plus-override model: `DECSCUSR 1-6` sets an explicit override, `DECSCUSR 0` / omitted `CSI SP q` / `RIS` restore the configured default, live reload advances the baseline across active and parked buffers while preserving active overrides, and `hollow` unfocused cursors render steady without blink wakeups.

### Manual Configuration Reload
- **Definition:** Complete-candidate validation and resource preparation committed atomically without restart across `Harbor Server` and attached clients ([ADR 0059](./adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0115](./adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0145](./adr/0145-configurable-terminal-cursor-style-and-decscusr-baseline.md)).
- **Constraints:** Advances OSC 10/11/12, OSC 4, and `[cursor]` reset baselines while preserving explicit OSC RGB and `DECSCUSR 1-6` overrides.

### Watched Configuration Reload
- **Definition:** Default-on debounced file-save trigger sharing `Manual Configuration Reload`'s strict atomic transaction ([ADR 0062](./adr/0062-watched-reload-and-new-session-launch-settings.md)).

### New-Session Launch Settings
- **Definition:** Default launch configuration (`[shell]`) specifying literal `env` overrides, `working_directory` (resolved relative to config file), and an optional `shell = "<id>"` reference to a `Reusable Shell Definition` ([ADR 0062](./adr/0062-watched-reload-and-new-session-launch-settings.md), [ADR 0134](./adr/0134-reusable-shell-definitions-and-launch-overrides.md)).
- **Constraints:** Applies to future spawned children only; `TERM=xterm-256color` and `OSC7577_TOKEN` are protected; child PTYs receive default `TERM_PROGRAM=Harbor` and `TERM_PROGRAM_VERSION` unless explicitly overridden; missing `working_directory` fails with no fallback; `shell` is mutually exclusive with `program`.

### Reusable Shell Definition
- **Definition:** Named shell-level executable catalog entry (`[shells.<id>]`, ASCII `[A-Za-z0-9_-]+`) declaring required `program`, optional default `args`, and optional base `environment` ([ADR 0134](./adr/0134-reusable-shell-definitions-and-launch-overrides.md)).
- **Synonyms:** Shell definition, Shell catalog entry
- **Constraints:** Forbids `directory`, shell-to-shell chaining, and unknown keys; referenced via `shell = "<id>"` by `[shell]` or `[profiles.<id>]` (supporting `args` replacement, `extra_args` appending, and launch-over-shell `environment` merging with case-insensitive replacement on Windows) without appearing directly in the Profile Chooser.

### Named Session Profile
- **Definition:** Named launch preset independent of `[shell]` and other profiles, optionally referencing a `Reusable Shell Definition` via `shell = "<id>"` ([ADR 0106](./adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0123](./adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](./adr/0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0134](./adr/0134-reusable-shell-definitions-and-launch-overrides.md)).
- **Synonyms:** Session profile
- **Constraints:** `shell` is mutually exclusive with `program` and forbidden on `[profiles.<id>.project]`; errors fail visibly. Launch directory precedence: explicit launch dir -> profile dir -> target group `default_directory` -> usable local `OSC 9;9`/`OSC 7` dir -> user home `~` -> process dir.

### Tab Group
- **Definition:** Server-owned collapsible container organizing tabs in the vertical `tab_rail` alongside top-level ungrouped tabs, with optional tilde-expanded `default_directory` and an independent per-group `persistent` toggle ([ADR 0123](./adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](./adr/0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0131](./adr/0131-dev-and-named-instance-server-isolation.md)).
- **Constraints:** Persistent definitions write to an isolated local `tab-groups.json` (never `config.toml` or auto-relaunched shells). Ordinary new-tab directory precedence inside the active pane's own group is validated local active-pane `OSC 9;9`/`OSC 7` CWD -> `default_directory` -> `[shell].directory` -> `~` (empty or non-active groups skip active-pane CWD). Top-level group drag reordering uses server-authoritative `GroupActionDto::MoveGroup` (IPC v35), treats other groups (with expanded members) as indivisible blocks, clamps below the ungrouped pinned-tab top zone ([ADR 0155](./adr/0155-tab-manual-rename-preset-color-tags-and-pinned-close-protection.md)), and updates `tab-groups.json` when `persistent = true` group order changes.

### Tab Organization & Pinning
- **Definition:** Server-authoritative per-tab metadata on `ServerTab` covering normalized manual `custom_title` (overriding dynamic `OSC 0`/`OSC 2` titles while tracking underlying `session.title`), fixed curated preset `color_tag` (`Red`, `Orange`, `Yellow`, `Green`, `Cyan`, `Blue`, `Purple` via `ProductTokens`), and `pinned` close protection with container-scoped pin-to-top ordering ([ADR 0058](./adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0111](./adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0155](./adr/0155-tab-manual-rename-preset-color-tags-and-pinned-close-protection.md)).
- **Synonyms:** Tab Color Tag, Pinned Tab
- **Constraints:** Unconfirmed user closes of a pinned tab (or its last pane) are refused by `harbor-server` and routed through `ConfirmationKind::ClosePinnedTab` (`ForceClose` bypasses on confirmation); non-last-pane closes and natural process exits bypass confirmation. Pinned tabs occupy a contiguous top zone within their owning container (ungrouped top-level rail or `TabGroup`) without leaving their group. Excludes `Floating Scratchpad Terminal`.

### Broadcast Input
- **Definition:** Opt-in per-tab mode (`ServerTab.broadcast_input`, default `false`) in `harbor-server` mirroring keyboard input, committed IME text, and confirmed paste across all panes of the active multi-pane tab ([ADR 0124](./adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0149](./adr/0149-async-bounded-pty-writer-and-conpty-pipe-buffers.md)).
- **Synonyms:** Pane Sync
- **Constraints:** Isolates IME preedit, pointer/selection, scroll, search, and other tabs; automatically clears on single-pane transition or maximize; requires visible warning borders, a persistent `BROADCAST` badge with one-click disable, and a tab-rail indicator; PTY write backpressure on one pane logs a warning without aborting delivery to healthy panes in the same tab.

### Quick Pane Layout Presets
- **Definition:** Server-authoritative multi-pane layout presets (`Equalize`, `Columns`, `Rows`, `Grid` for `4–6` panes, and `Main + Stack` for `3–6` panes at a `0.60 / 0.40` root split) strictly scoped to `2..=6`-pane tabs over `harbor-ipc` (`PROTOCOL_VERSION` 22) and exposed via 5 unbound palette-visible commands plus inline `PaneHoverPill` buttons ([ADR 0115](./adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0124](./adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0132](./adr/0132-opt-in-workspace-layout-and-session-restoration.md), [ADR 0135](./adr/0135-pane-maximize-affordances-and-drag-rearrangement.md)).
- **Constraints:** Hides preset buttons and divider on narrow panes so Maximize/Close stay unclipped; `Main + Stack` promotes the clicked pill's pane (or `focused_pane` from palette/keybinding) to the left slot, `Columns`/`Rows`/`Grid` preserve `collect_preorder`, and `Equalize` rebalances same-axis split chains without changing tree structure; preserves live sessions, `focused_pane`, and `Broadcast Input`, auto-restores maximized tabs, and marks `Workspace Session Persistence` dirty.

### Workspace Session Persistence
- **Definition:** Opt-in (`[workspace].restore_session`, default `false`) cold-start restoration of single-window server-owned layout topology, per-pane `profile_id`, validated local `OSC 9;9`/`OSC 7` CWD, and backward-compatible optional per-tab `custom_title`, `color_tag`, and `pinned` metadata via an isolated atomic `workspace-state.json` file ([ADR 0132](./adr/0132-opt-in-workspace-layout-and-session-restoration.md), [ADR 0155](./adr/0155-tab-manual-rename-preset-color-tags-and-pinned-close-protection.md)).
- **Constraints:** Separate from hot reattach and client-owned `window-state.json`; never stores env vars, secrets, or command history; resets `Broadcast Input` to `false`; degrades missing CWD (`group.default_directory` -> `[shell].working_directory` -> `~`) or missing profile (default `[shell]` with non-blocking notice).

### Session Profile Save
- **Definition:** User-confirmed preset snapshot (`Quick Save`) recognizing local `pwsh`, WSL `bash`, or direct-SSH `bash` via guided shell integration and remembering the last recognized `pi`/Codex/Claude Code/OpenCode invocation with original arguments (venv deferred), optionally prefilled from verified local `OSC 7577` resume records ([ADR 0110](./adr/0110-last-recognized-agent-launch-with-original-arguments.md), [ADR 0133](./adr/0133-osc7577-program-resume-protocol-and-trust-policy.md)).
- **Synonyms:** Quick Save
- **Constraints:** Unknown directory/context is shown for correction, suspected secrets require user action, and writes preserve unrelated settings/comments and reject conflicts.

### File Path & Clipboard Image Injection
- **Definition:** Coordinate hit-tested local file drag-and-drop insertion paired with text-first `app.paste` fallback for clipboard screenshots gated by `[clipboard].paste_image_path` (default `true`) ([ADR 0138](./adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md)).
- **Constraints:** Encodes screenshots as lossless PNG in a current-user-DACL, portable/instance-isolated store (`128 MiB` raw / `32 MiB` PNG cap, `50` files / `128 MiB` FIFO, `24h` TTL on startup/write, no clean-exit wipe); formats paths server-side by shell family while rejecting control characters and refusing remote `ssh` sessions without automatic upload.

### External Editor Output Inspection
- **Definition:** Single smart command (`shell.open-output-in-editor`, unbound by default, palette-visible) exporting focused/selected/latest primary-buffer `OSC 133` command output (or visible viewport fallback) as plain reflow-normalized UTF-8 text to a temporary `.txt` snapshot opened in an external editor ([ADR 0144](./adr/0144-external-editor-output-inspection-and-snapshot-policy.md)).
- **Constraints:** Resolves `[editor]` (`program` + `args`, atomic reload) -> `$VISUAL` -> `$EDITOR` (structured argv without shell interpolation) -> `notepad.exe`; snapshots use a bounded, isolated, current-user-DACL `editor-snapshots` directory without clean-exit wipe and never appear in logs or diagnostics.

### Application Keybindings
- **Definition:** Structured `[keybindings.*]` TOML tables validated atomically as a complete override set; matched available commands return `Consumed` or `PassThrough` before terminal input ([ADR 0040](./adr/0040-application-command-dispatch-and-keybinding-precedence.md)).

### Command Palette
- **Definition:** Searchable application-owned presentation of palette-visible `AppCommand`s sharing registry availability ([ADR 0069](./adr/0069-command-palette-source-aware-availability-and-focus.md)).
- **Constraints:** Disables unavailable items without reason text, prevents PTY input leakage, and honors result-specific focus destinations.

### Terminal Theme
- **Definition:** Terminal-only color scheme independent of `Application Appearance Mode`; theme changes must not recolor chrome, buttons, or rail ([ADR 0058](./adr/0058-terminal-themes-separate-from-application-appearance.md)).

### Application Appearance Mode
- **Definition:** Application-wide chrome and overlay appearance boundary (`system` default, `dark`, `light`, `high-contrast`), Windows accessibility fallbacks (`reduced_transparency`, `reduced_motion`, high-contrast auto-detection with explicit overrides), live `[appearance]` reload, and non-persisting `Command Palette` runtime overrides ([ADR 0058](./adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0070](./adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0121](./adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).

### Harbor Server
- **Definition:** Resident Windows background daemon (`harbor-server.exe`) owning `harbor-pty` child processes, VT parsing, `harbor-terminal` screen/scrollback state, `TabManager` topology, config watching/reload, and `System Tray Host`, persisting across frontend window close until explicitly exited ([ADR 0115](./adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
- **Synonyms:** harbor-server, Terminal Daemon, Resident Tray Daemon

### Harbor Client
- **Definition:** Thin Windows frontend (`harbor.exe`) owning OS window management, `harbor-widget`/`wgpu` rendering of server snapshots and deltas, input capture, and host-side UI effects while attaching to `Harbor Server` and releasing GPU resources when closed ([ADR 0115](./adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
- **Synonyms:** harbor, Frontend Client

### Local IPC Transport
- **Definition:** Local Windows Named Pipe (`harbor-ipc`) connecting `Harbor Client` and `Harbor Server` ([ADR 0115](./adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0131](./adr/0131-dev-and-named-instance-server-isolation.md)).
- **Constraints:** Scoped per user and additionally isolated by install directory under `Portable Distribution Mode`, canonical executable directory for non-portable debug builds, or explicit `--instance`/`HARBOR_INSTANCE` and `--pipe`/`HARBOR_IPC_PIPE` overrides.

### System Tray Host
- **Definition:** `Harbor Server`-owned Windows notification area icon and menu controller staying resident even at zero active sessions, focusing/launching `Harbor Client`, opening tabs, and triggering explicit server shutdown, with distinct tray identification for portable and dev/named instances ([ADR 0115](./adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0131](./adr/0131-dev-and-named-instance-server-isolation.md)).

### Attention Navigation
- **Definition:** Server-tracked per-pane attention state triggered on a non-focused pane by `OSC 7501` `waiting_input` or `error`, an `OSC 9`/`OSC 777` notification, or `OSC 9;4` `error`/`paused`, cleared when focused or activated ([ADR 0127](./adr/0127-agent-progress-status-notifications-and-attention-navigation.md)).
- **Constraints:** `app.next-attention-pane` (default `Ctrl+Shift+A`) cycles pending-attention panes in tab-rail + pane order and auto-expands collapsed `Tab Group`s containing the target tab.

### Floating Scratchpad Terminal
- **Definition:** Single window-wide `ServerSession` owned by `Harbor Server` outside `tabs` and `rail_order`, rendered in a dedicated `Portal` layer above the workspace/tab rail and below `PopupSlot` modals with `Native Glass Material`, drag/resize, outside-click collapse, `Esc` pass-through, default `Ctrl+Shift+J` toggle, and lossless Promote-to-Tab transfer ([ADR 0137](./adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)).
- **Constraints:** Minimizing while alive shows an on-demand bottom-right (`End, End`) corner pill reusing the `Hidden` Tab Rail idle-ghost fade; excluded from cold-start `Workspace Session Persistence`; expanded scratchpads support isolated `CurrentPane` scrollback search (`ScratchpadController` + `ServerWorkspace::scratchpad_search`) outside `PopupSlot` as an adaptive top-right overlay inside the floating window (reusing `SearchQuery`/`SearchMatches` by `session_id` without disturbing main-workspace search, returning focus to the scratchpad PTY on close, and auto-closing/clearing highlights on minimize, close, promote, or reset).

### CLI Control Plane
- **Definition:** Scriptable `harbor.exe ctl` subcommand suite (`ls`, `new`, `split`, `send`, `capture`, `focus`, with `--json` output) issuing non-displacing one-shot `ConnectMode::Control` requests over `Local IPC Transport` (`harbor-ipc`) to manage regular tabs, groups, and panes without spawning a GUI window ([ADR 0139](./adr/0139-cli-control-plane-over-harbor-ipc.md)).
- **Synonyms:** harbor ctl
- **Constraints:** Never auto-starts `Harbor Server`; uses `HARBOR_PANE_ID` for default targeting; `send` targets a single pane ignoring `Broadcast Input` and paste confirmation; `capture` is strictly read-only plain text; excludes `Floating Scratchpad Terminal` in v1.
