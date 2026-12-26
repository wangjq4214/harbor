# Context

Project-specific domain concepts, ownership boundaries, and terminology. Code-obvious widget/VT primitives and user documentation live in `crates/`, `src/`, and `docs/`. Linked ADRs preserve architectural rationale.

## Domain Index

| Domain | File | Entry Count |
| --- | --- | ---: |
| Terminal Protocol | [CONTEXT-terminal-protocol.md](./CONTEXT-terminal-protocol.md) | 15 |

## Widget & Desktop Architecture

### Harbor Widget Runtime
- **Definition:** Declarative Rust/wgpu UI runtime (`harbor-widget`) executing pull-based `Signal` reactivity, `View` → `Fiber` reconciliation, layout, and retained GPU `SceneGraph` / `SceneDelta` encoding, organized externally behind a three-tier layered API (`prelude`/`style`/`state`/`widgets`, `ext`, and `runtime`/`effects`/`winit`; [ADR 0140](./adr/0140-harbor-widget-layered-external-api-design.md)).
- **Synonyms:** Widget Runtime, Runtime

### Widget Animation
- **Definition:** Runtime-driven declarative animation mechanism in `harbor-widget` providing non-linear easing curves, spring physics, mid-flight retargeting, and exit-transition presence driven by `Runtime::update(now)` (`ControlFlowEffect::Poll` while active, settling to `Wait`) while snapping immediately under `Theme.reduced_motion` ([ADR 0130](./adr/0130-widget-runtime-driven-animation-api.md)).
- **Relationships:**
  - belongs to Harbor Widget Runtime
  - references Application Appearance Mode

### Reusable Widget Component
- **Definition:** A `harbor-widget` mechanism meaningful in a non-terminal application without interpreting Harbor business types. Consumer count and icon names do not determine ownership; product composition, command meaning, and policy remain application-owned ([ADR 0064](./adr/0064-widget-and-application-component-ownership.md)).
- **Relationships:**
  - belongs to Harbor Widget Runtime

### Widget Child Contract
- **Definition:** Component-owned construction classification: `Leaf` (no attachable slot; child block fails compilation), `SingleChild` (0–1 child), and `MultiChild` (ordered 0+ children). Setters and `view!` child blocks replace existing content (empty clears), while `push_child`/`extend_children` append; dynamic violations return `ChildConstructionError` in handwritten builders and panic at construction in `view!` ([ADR 0080](./adr/0080-unify-child-cardinality-and-replacement-semantics.md)).
- **Relationships:**
  - belongs to Harbor Widget Runtime
  - references Widget View Macro

### Widget View Macro
- **Definition:** Default declarative Rust-expression `view!` syntax for application UI composition (`;`, `expression => { children }`, `for`/`if`/`match`; no `cx` parameter). Every position—root, child, and content slot—supplies the same deferred `IntoChildView` description, with root Fibers allocated at the Runtime top level ([ADR 0079](./adr/0079-defer-root-construction-and-unify-content-slot-boundaries.md), [ADR 0116](./adr/0116-prefer-view-macro-for-application-ui-composition.md)).
- **Synonyms:** view! DSL
- **Relationships:**
  - belongs to Harbor Widget Runtime

### Native Glass Material
- **Definition:** Native Rust/wgpu adaptation of Glass-HQ/liquid-glass over in-window content (`BackdropFilter` / Liquid Glass engine), evolving from the initial static blur/refraction/rim port to a full QuartzCore-modeled shared Mipmap blur pyramid, continuous-curvature corners (Squircle), interpolable `GlassRecipe`s (`Regular`, `Clear`, `Lens`, `Knob`, `Thumb`), multi-shape SDF melting (`GlassGroup`), directional `ProgressiveBlur`, async local luminance `Auto Tone`, layout-neutral 2D visual `Transform` / `uContent` lens capture, and spring/gesture physics (`Flex`, `Drift`, `Lens`, `Morph`), spanning persistent floating-island chrome and overlays on hardware GPUs while degrading to zero-pass opaque solid surfaces under WARP, `reduced_transparency`, or `HighContrast` and keeping foreground terminal glyphs sharp. Application presets (`GlassAppearance`) and overrides stay code-level in `harbor-app-ui`, not in `config.toml` ([ADR 0070](./adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0146](./adr/0146-full-native-liquid-glass-engine-and-compositing.md), [ADR 0147](./adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)).
- **Relationships:**
  - references Windows Acrylic Backdrop
  - references Widget Animation
  - references Application Appearance Mode

### Portal
- **Definition:** Root-composable `harbor-widget` escape presenting declared content in a root-level overlay outside its parent's layout and clipping without consuming terminal space ([ADR 0063](./adr/0063-root-composable-escape-and-quiet-configuration-notices.md)).
- **Synonyms:** Escape component
- **Relationships:**
  - belongs to Harbor Widget Runtime

### Notification Presentation
- **Definition:** Reusable widget `NotificationCard` presentation with local pressed/scroll state; Harbor owns placement (top-right, non-modal, no focus theft), eligibility, quiet suppression of absent-file/routine reloads, deduplication, and 3-second auto-expiry for all floating notices including errors ([ADR 0063](./adr/0063-root-composable-escape-and-quiet-configuration-notices.md), [ADR 0064](./adr/0064-widget-and-application-component-ownership.md)).
- **Relationships:**
  - depends on Portal
  - references Reusable Widget Component

### Runtime Host
- **Definition:** Combined native hosting boundary split between reusable `Winit Adapter` infrastructure (`harbor-widget::winit`) and `Application Business Host` event-loop, multi-window, and fatal/exit policy ([ADR 0088](./adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md)).
- **Synonyms:** Native Widget Host
- **Relationships:**
  - contains Winit Adapter
  - contains Application Business Host
  - contains Harbor Widget Runtime

### Winit Adapter
- **Definition:** Feature-gated `harbor-widget::winit` adapter owning per-window creation, `Surface` and `Runtime` lifetimes, generic wgpu initialization, scheduling (`host_deadline`), presentation, shared GPU fatal fault reporting, and optional dev-only HMR root replacement ([ADR 0088](./adr/0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md)).
- **Relationships:**
  - contains Harbor Widget Runtime

### Application Business Host
- **Definition:** The `harbor` binary host layer coordinating `EventLoop`/`ApplicationHandler`, IPC client lifecycle, host effects (clipboard, hyperlinks, confirmation input gate), and fatal/exit decisions while delegating generic window/wgpu/HMR mechanics to `Winit Adapter`.
- **Synonyms:** Application Host, App
- **Relationships:**
  - communicates with Harbor Widget Runtime

### Application UI Composition
- **Definition:** Presentation layer in `harbor-app-ui` (separate reloadable crate) and `harbor-app` owning workspace, tab rail, command palette, search bar, notifications, confirmation overlays, and `GlassAppearance` presets ([ADR 0064](./adr/0064-widget-and-application-component-ownership.md), [ADR 0113](./adr/0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md)). Multi-layer or dynamic trees default to `Widget View Macro` ([ADR 0116](./adr/0116-prefer-view-macro-for-application-ui-composition.md)).
- **Relationships:**
  - communicates with Application Business Host
  - depends on Reusable Widget Component
  - references Widget View Macro

### Application-Layer Widget Hot Reload
- **Definition:** Strictly dev-only Windows `cdylib` hot reload in `harbor-widget::winit` and `harbor-app-ui` (with optional `harbor-dev-dylib` linking) that swaps UI presentation roots while keeping host/server state intact; release builds remain statically linked and HMR-free ([ADR 0113](./adr/0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md), [ADR 0114](./adr/0114-dev-live-widget-protocol-roadmap.md)).
- **Synonyms:** Widget HMR, UI hot reload
- **Relationships:**
  - belongs to Winit Adapter

### Desktop Pointer Cursor Policy
- **Definition:** Harbor chooses cursor shapes by interaction meaning rather than clickability: ordinary buttons, tabs, and menu items keep the default arrow; hyperlinks use the hand pointer; text editors use I-beam; dividers use resize cursors.

### In-Window Confirmation Overlay
- **Definition:** Main-window native liquid-glass overlay participating in `PopupSlot` single-slot exclusivity for multiline paste and OSC 52 clipboard-write confirmation without spawning a secondary OS window ([ADR 0077](./adr/0077-extensible-exclusive-application-popups.md), [ADR 0111](./adr/0111-in-window-liquid-glass-confirmation-overlay.md)).
- **Synonyms:** Confirmation Overlay
- **Relationships:**
  - depends on Confirmation Input Gate
  - depends on Portal

### Confirmation Input Gate
- **Definition:** Application-owned gate (`FocusScope::modal(true)`) blocking workspace shortcuts, terminal PTY keyboard input, and new paste/OSC 52 requests while an `In-Window Confirmation Overlay` is active ([ADR 0111](./adr/0111-in-window-liquid-glass-confirmation-overlay.md)).

### Windows Acrylic Backdrop
- **Definition:** Four-tier host/compositor backdrop chain behind the main window (WASDK `DesktopAcrylicController` → DWM `DWMSBT_TRANSIENTWINDOW` → `AccentPolicy` → opaque `#1E1E1E` fallback), independent of terminal palette and tint ([ADR 0026](./adr/0026-unified-window-backdrop-tint-chain.md)). Unavailable backdrop forces window base and terminal background opaque.
- **Relationships:**
  - belongs to Runtime Host
  - depends on Dual Composition Target Stack

### Dual Composition Target Stack
- **Definition:** WASDK-only same-HWND composition stack: lower `topmost=false` `DesktopWindowTarget` hosts acrylic; separate upper `topmost=true` classic DirectComposition target hosts transparent wgpu ([ADR 0028](./adr/0028-dual-composition-target-stack.md)).
- **Relationships:**
  - belongs to Runtime Host
  - implements Windows Acrylic Backdrop

## Terminal Domain

### Terminal
- **Definition:** GPU-independent engine/session abstraction (`harbor-terminal`) owning screen state, VT parsing, input, selection, timing, and PTY I/O ([ADR 0045](./adr/0045-gpu-independent-terminal-core-boundary.md)). A separate wgpu renderer consumes row-shared incremental snapshots validated by mutation revision and exact snapshot identity; reading never acknowledges damage ([ADR 0094](./adr/0094-mutation-revisions-and-incremental-terminal-updates.md)).

### ExternalSurface
- **Definition:** Widget escape emitting `Primitive::External` + `ExternalDrawId` and registering draw/input/scheduling handlers via `BuildCx`. Direct pointer focus forwards keyboard input including Tab without participating in Tab/Shift+Tab traversal.
- **Synonyms:** External Draw Widget

### Terminal Widget Bridge
- **Definition:** Application component adapting `harbor-widget` rendering and input into terminal boundary types while embedding `Terminal` through `ExternalSurface`.
- **Relationships:**
  - references ExternalSurface
  - references Terminal

### Shared Terminal Render Resources
- **Definition:** Per-window frontend render resource bundle sharing `FontBook` (with a shared D3D11 WARP + Direct2D offscreen presenter), dynamic power-of-two `GlyphAtlas` / `ColorAtlas` textures, `wgpu::RenderPipeline`s, CPU staging scratch, and a window-wide Kitty image VRAM LRU budget across all panes, paired with active-tab-only lazy GPU pane lifecycle ([ADR 0125](./adr/0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md)).
- **Relationships:**
  - belongs to Harbor Client
  - references Terminal
  - references Emoji Sequence Presentation

### Emoji Sequence Presentation
- **Definition:** DirectWrite whole-unit sequence shaping and Direct2D offscreen color tiles feeding a separate bounded wgpu color atlas while keeping ordinary monospace text on the R8 path ([ADR 0054](./adr/0054-color-emoji-offscreen-presentation.md)). Uniform fitting/clipping never alters model width or copied text; right-edge two-cell promotion wraps even when DECAWM is disabled ([ADR 0105](./adr/0105-two-cell-sequence-promotion-wraps-with-decawm-disabled.md)).

### Nerd Font Icon Presentation
- **Definition:** Official Nerd Fonts collection glyphs render at natural size/proportions for current font/DPI and overflow logical cells naturally, accepting visual overlap rather than clipping or altering logical columns, text, wrapping, or selection ([ADR 0093](./adr/0093-natural-overflow-nerd-font-icons.md)).

### Screen Resize
- **Definition:** Buffer-specific resize: primary/scrollback logical reflow versus alternate-screen rectangular resize ([ADR 0042](./adr/0042-content-anchors-and-buffer-specific-resize.md)), with the Windows ConPTY live-primary geometry exception under `Reflow` ([ADR 0052](./adr/0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md)).

### Reflow
- **Definition:** Re-wraps primary logical lines (minimum 2 columns) recomputing soft-wrap markers and projections. History/non-ConPTY reflow trims only ordinary default-style, unprotected, non-hyperlinked trailing spaces not needed by live/saved cursors ([ADR 0046](./adr/0046-trim-ordinary-trailing-spaces-during-primary-reflow.md)); Windows ConPTY live-primary follows producer text/cursor geometry and clips overflowing style-only tails while preserving `wrapForced` prefixes and `PreserveLiveTop` ([ADR 0052](./adr/0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md)).
- **Relationships:**
  - belongs to Screen Resize

### Meaningful Blank
- **Definition:** Retained logical blank content (printed spaces, styled/decorated or hyperlinked blanks) distinct from unwritten capacity and generated wide-cell padding; default-style erase leaves capacity while styled erase leaves meaningful blanks ([ADR 0042](./adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0051](./adr/0051-modern-sgr-decoration-and-blank-retention-policy.md)).

### Content Anchor
- **Definition:** Durable logical position `(logical line identity, logical offset, affinity)` for selections, review viewport, and cursors; physical `(generation, column)` is only a derived projection ([ADR 0042](./adr/0042-content-anchors-and-buffer-specific-resize.md)).

### Reflow Capacity Eviction
- **Definition:** Oldest-first eviction enforcing dual independent per-session primary-history ceilings—physical rows (default `4000`, max `16000`) and retained UTF-8 source bytes (default `4 MiB`, max `16 MiB`)—plus a fixed `1024`-byte protective cap per text unit across primary and alternate viewports ([ADR 0073](./adr/0073-session-history-accounting-and-text-unit-overflow.md), [ADR 0075](./adr/0075-calibrated-history-and-text-unit-limits.md)).
- **Relationships:**
  - references Content Anchor

### Transactional Terminal Resize
- **Definition:** Acquire `PTY Resize Barrier`, parse pre-ACK bytes under old geometry, prepare buffers/mappings, resize PTY, and commit via allocation-free swap (retaining prior geometry or entering explicit fault recovery on failure). Multi-tab allocation resize uses bounded, active-priority, fair cross-tab scheduling ([ADR 0096](./adr/0096-bounded-multi-tab-resize-scheduling.md)).
- **Relationships:**
  - belongs to Screen Resize
  - depends on PTY Resize Barrier

### PTY Resize Barrier
- **Definition:** Interruptible epoch-qualified reader acknowledgement emitted after publishing every completed pre-barrier read exactly once, acquired via nonblocking event-driven shared reader dispatch without holding a `Terminal` lock ([ADR 0095](./adr/0095-event-driven-resize-barrier-and-shared-reader-dispatch.md)).

### Synchronized Output Mode
- **Definition:** DEC private mode `?2026` batching terminal output via a saturating session-owned nesting counter while forcing presentation every 100 ms in the Runtime scheduler (`RIS`/session-close clear; `DECSTR` preserves) ([ADR 0022](./adr/0022-synchronized-output-presentation-recovery.md)).

## Configuration, Profiles & Client-Server Architecture

### TOML User Settings
- **Definition:** User preferences from `~/.harbor/config.toml` (unless `Portable Distribution Mode` is active). Startup uses defaults/independent field fallback and whole-palette fallback; live reload requires strict complete-candidate acceptance ([ADR 0059](./adr/0059-atomic-manual-reload-and-terminal-only-fonts.md)).

### Portable Distribution Mode
- **Definition:** Windows ZIP mode selected by `harbor.portable` beside `harbor.exe`: reads `config.toml` beside the executable and never reads/writes `~/.harbor/config.toml` automatically; explicit Quick Save targets only the portable file ([ADR 0057](./adr/0057-windows-installation-and-portable-isolation.md), [ADR 0110](./adr/0110-last-recognized-agent-launch-with-original-arguments.md)). Release logs remain in `~/.harbor/` ([ADR 0113](./adr/0113-diagnostics-crash-reporting-and-release-readiness.md)).
- **Synonyms:** full portable mode
- **Relationships:**
  - references TOML User Settings

### Terminal Font Policy
- **Definition:** Top-level `[font]` governs terminal rendering and grid metrics only (`family`, `size` `6–144`, ordered `fallback`), while `[font.ui]` independently governs widget/chrome fonts (`family` defaulting to the OS system UI font, `size` `8–32` logical dp defaulting to `14.0`, ordered `fallback`). Both surfaces share isolated `FontBook` instances resolving `primary → fallback[] → DirectWrite system fallback` and support atomic live reload without restarting shells or clearing buffers ([ADR 0059](./adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0142](./adr/0142-independent-terminal-and-ui-font-fallback-chains.md)).

### Terminal Cursor Policy
- **Definition:** Independent top-level `[cursor]` table governing terminal cursor defaults (`shape`: `block` / `underline` / `bar`, `blink`: `bool`, `unfocused`: `hidden` / `hollow`, defaulting to `block`, `true`, `hidden`), kept separate from chrome-only `[appearance]`. Uses a baseline-plus-override model mirroring OSC 10/11/12: `DECSCUSR 1–6` sets an explicit override, `DECSCUSR 0` / omitted `CSI SP q` and `RIS` restore the configured default, and atomic live reload advances the baseline across active and saved/parked buffers while preserving active overrides. Clients sync `cursor` via `ConfigUpdateDto` over `harbor-ipc` v24 and render `hollow` unfocused cursors as steady non-blinking outlines without blink wakeups ([ADR 0145](./adr/0145-configurable-terminal-cursor-style-and-decscusr-baseline.md)).
- **Relationships:**
  - references TOML User Settings
  - references Manual Configuration Reload
  - references Terminal
  - references Harbor Server
  - references Harbor Client
  - references Local IPC Transport

### Manual Configuration Reload
- **Definition:** Complete-candidate validation and resource preparation committed atomically without restart (`harbor-server` commits history/colors/live `clipboard.osc52_write`/`[cursor]` baseline while clients update terminal font metrics and unfocused cursor rendering over IPC), advancing OSC 10/11/12, OSC 4, and `[cursor]` reset baselines while preserving explicit OSC RGB and `DECSCUSR 1–6` overrides ([ADR 0059](./adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0115](./adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0145](./adr/0145-configurable-terminal-cursor-style-and-decscusr-baseline.md)).
- **Relationships:**
  - references TOML User Settings

### Watched Configuration Reload
- **Definition:** Default-on debounced file-save trigger sharing `Manual Configuration Reload`'s strict atomic transaction ([ADR 0062](./adr/0062-watched-reload-and-new-session-launch-settings.md)).
- **Relationships:**
  - depends on Manual Configuration Reload

### New-Session Launch Settings
- **Definition:** Default launch configuration (`[shell]`) specifying literal `env` overrides (`TERM=xterm-256color` and `OSC7577_TOKEN` protected; child PTY environments receive default `TERM_PROGRAM=Harbor` and `TERM_PROGRAM_VERSION`, overriding values inherited from parent terminals while allowing explicit `[shells.<id>.environment]` / `[shell.environment]` / `[profiles.*.environment]` overrides) and `working_directory` (resolved relative to config file; no fallback on missing directory) for future spawned children only, optionally referencing a `Reusable Shell Definition` via `shell = "<id>"` (mutually exclusive with `program`) with `args` replacement, `extra_args` appending, and launch-over-shell `environment` merging ([ADR 0062](./adr/0062-watched-reload-and-new-session-launch-settings.md), [ADR 0134](./adr/0134-reusable-shell-definitions-and-launch-overrides.md)).
- **Relationships:**
  - references TOML User Settings
  - references Reusable Shell Definition

### Reusable Shell Definition
- **Definition:** Named shell-level executable catalog entry (`[shells.<id>]`, ASCII `[A-Za-z0-9_-]+`) declaring a required `program`, optional default `args`, and optional base `environment` with no `directory`, no shell-to-shell chaining, and unknown keys rejected as errors. Referenced explicitly via `shell = "<id>"` by `New-Session Launch Settings` (`[shell]`) or `Named Session Profile` (`[profiles.<id>]`), supporting `args` replacement, `extra_args` appending, per-launch `directory`, and launch-over-shell `environment` merging (case-insensitive key replacement on Windows) without appearing directly in the Profile Chooser ([ADR 0134](./adr/0134-reusable-shell-definitions-and-launch-overrides.md)).
- **Synonyms:** Shell definition, Shell catalog entry
- **Relationships:**
  - references TOML User Settings
  - references New-Session Launch Settings

### Named Session Profile
- **Definition:** Named launch preset independent of `[shell]` and other profiles, optionally referencing a `Reusable Shell Definition` via `shell = "<id>"` (mutually exclusive with `program`; forbidden on `[profiles.<id>.project]`), failing visibly on error. Launch directory priority: explicit launch dir → profile dir → target group `default_directory` → usable local `OSC 9;9` / `OSC 7` dir → user home `~` → process dir ([ADR 0106](./adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0123](./adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](./adr/0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0134](./adr/0134-reusable-shell-definitions-and-launch-overrides.md)).
- **Synonyms:** Session profile
- **Relationships:**
  - references New-Session Launch Settings
  - references Reusable Shell Definition

### Tab Group
- **Definition:** Server-owned collapsible container organizing tabs in the vertical `tab_rail` alongside top-level ungrouped tabs, with an optional tilde-expanded `default_directory` (for ordinary new tabs inside the active pane's own group, precedence is validated local active-pane `OSC 9;9`/`OSC 7` CWD → `default_directory` → `[shell].directory` → `~`; empty or non-active groups use `default_directory` → `[shell].directory` → `~`; `default_directory` also serves as split fallback after source-pane CWD and when a `Named Session Profile` omits `directory`) and an independent per-group `persistent` toggle writing definitions (never `config.toml` or auto-relaunched shells) to a dedicated local state file (`~/.harbor/tab-groups.json`, portable directory, or isolated per-instance path for debug-dev and explicit named instances) ([ADR 0123](./adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md), [ADR 0128](./adr/0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0131](./adr/0131-dev-and-named-instance-server-isolation.md)).
- **Relationships:**
  - belongs to Harbor Server
  - references Named Session Profile
  - references Portable Distribution Mode
  - references Application UI Composition

### Broadcast Input
- **Definition:** Opt-in per-tab mode (`ServerTab.broadcast_input`, default `false`) in `harbor-server` mirroring keyboard input, committed IME text, and confirmed paste across all panes of the active multi-pane tab while isolating preedit, pointer/selection, scroll, search, and other tabs; automatically clears on single-pane transition or maximize and requires visible high-contrast pane warning borders, a persistent `BROADCAST` badge with one-click disable, and a tab-rail indicator ([ADR 0124](./adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)).
- **Synonyms:** Pane Sync
- **Relationships:**
  - belongs to Harbor Server
  - references Application UI Composition

### Quick Pane Layout Presets
- **Definition:** Server-authoritative multi-pane layout presets (`Equalize`, `Columns`, `Rows`, `Grid` for `4–6` panes, and `Main + Stack` for `3–6` panes at a `0.60 / 0.40` root split) strictly scoped to `2..=6`-pane tabs over `harbor-ipc` (`PROTOCOL_VERSION` 22) and exposed via 5 unbound palette-visible commands plus inline `PaneHoverPill` buttons (hidden along with their divider on narrow panes so Maximize/Close stay unclipped). `Main + Stack` promotes the clicked pill's pane (or `focused_pane` from palette/keybinding) to the left slot, `Columns`/`Rows`/`Grid` preserve `collect_preorder`, and `Equalize` rebalances same-axis split chains to equal shares without changing tree structure; all presets preserve live sessions, `focused_pane`, and `Broadcast Input`, auto-restore maximized tabs, and mark `Workspace Session Persistence` dirty ([ADR 0115](./adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0124](./adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0132](./adr/0132-opt-in-workspace-layout-and-session-restoration.md), [ADR 0135](./adr/0135-pane-maximize-affordances-and-drag-rearrangement.md)).
- **Relationships:**
  - belongs to Harbor Server
  - references Broadcast Input
  - references Workspace Session Persistence
  - references Application UI Composition

### Workspace Session Persistence
- **Definition:** Opt-in (`[workspace].restore_session`, default `false`) cold-start restoration of single-window server-owned layout topology (groups reconciled by ID with `tab-groups.json`, `rail_order`, tabs, pane split trees/ratios, active tab, focused/maximized pane), per-pane `profile_id`, and validated local `OSC 9;9`/`OSC 7` CWD via an isolated atomic `workspace-state.json` file (Installed, `Portable Distribution Mode`, and dev/named-instance paths). Separate from hot reattach to live `Harbor Server` sessions and client-owned `window-state.json`; persists debounced runtime updates plus clean-shutdown flushes (empty snapshot when all tabs close), never stores environment variables/secrets/command history, resets `Broadcast Input` to `false`, degrades safely on missing CWD (`group.default_directory` → `[shell].working_directory` → `~`) or missing `Named Session Profile` (default `[shell]` with non-blocking notice), and reserves an optional `resume` slot for future OSC 7577 integration ([ADR 0132](./adr/0132-opt-in-workspace-layout-and-session-restoration.md)).
- **Relationships:**
  - belongs to Harbor Server
  - references Tab Group
  - references Named Session Profile
  - references Portable Distribution Mode
  - references Broadcast Input

### Session Profile Save
- **Definition:** User-confirmed preset snapshot (`Quick Save`) recognizing local `pwsh`, WSL `bash`, or direct-SSH `bash` via guided shell integration and remembering the last recognized `pi`/Codex/Claude Code/OpenCode invocation with original arguments (venv deferred); verified local `OSC 7577` resume records may also serve as an optional prefill source under the same review and credential rules ([ADR 0133](./adr/0133-osc7577-program-resume-protocol-and-trust-policy.md)). Unknown directory/context is shown for correction, suspected secrets require user action, and writes preserve unrelated settings/comments and reject conflicts ([ADR 0110](./adr/0110-last-recognized-agent-launch-with-original-arguments.md)).
- **Synonyms:** Quick Save
- **Relationships:**
  - references Named Session Profile
  - references TOML User Settings
  - references OSC 7577 Program Resume Protocol

### File Path & Clipboard Image Injection
- **Definition:** Coordinate hit-tested local file drag-and-drop insertion (multi-file coalesced, pane-hover highlighted, focusing the target pane, isolated from `Broadcast Input`, and suppressed under modal overlays or outside active panes) paired with text-first `app.paste` fallback for clipboard screenshots gated by `[clipboard].paste_image_path` (default `true`). Encodes screenshots as lossless PNG inside a current-user-DACL, portable/instance-isolated temp store with fixed bounds (`128 MiB` raw RGBA / `32 MiB` PNG cap, `50` files / `128 MiB` FIFO eviction, `24h` TTL cleanup on startup and write, no wipe on clean exit); formats and translates paths server-side by shell family (`pwsh`/`powershell`, `cmd`, `wsl.exe`, Git Bash) while rejecting control characters and refusing remote `ssh` sessions without automatic upload over `harbor-ipc` (`PROTOCOL_VERSION` 18) ([ADR 0138](./adr/0138-drag-drop-file-paths-and-clipboard-image-injection.md)).
- **Relationships:**
  - references TOML User Settings
  - references Harbor Client
  - references Harbor Server
  - references Local IPC Transport
  - references Broadcast Input
  - references Confirmation Input Gate
  - references Portable Distribution Mode
  - references Notification Presentation

### External Editor Output Inspection
- **Definition:** Single smart command (`shell.open-output-in-editor`, unbound by default, palette-visible and keybindable) exporting focused/selected/latest primary-buffer `OSC 133` command output as plain reflow-normalized UTF-8 text—or falling back to the current visible viewport when no tracked command output is available or in alternate screen—to a bounded, isolated, current-user-DACL `.txt` snapshot opened in an external editor. Resolves `[editor]` (`program` + `args`, atomic reload) → `$VISUAL` → `$EDITOR` (structured argv without shell interpolation) → Windows `notepad.exe`, with `Harbor Server` extracting authoritative text over `Local IPC Transport` (`harbor-ipc` v23) and `Harbor Client` writing the snapshot and spawning the editor ([ADR 0144](./adr/0144-external-editor-output-inspection-and-snapshot-policy.md)).
- **Relationships:**
  - references Shell Integration Workflows
  - references TOML User Settings
  - references Harbor Client
  - references Harbor Server
  - references Local IPC Transport
  - references Confirmation Input Gate
  - references Portable Distribution Mode
  - references Notification Presentation

### Application Keybindings
- **Definition:** Structured `[keybindings.*]` TOML tables validated atomically as a complete override set; matched available commands return `Consumed` or `PassThrough` before terminal input ([ADR 0040](./adr/0040-application-command-dispatch-and-keybinding-precedence.md)).

### Command Palette
- **Definition:** Searchable application-owned presentation of palette-visible `AppCommand`s sharing registry availability, disabling unavailable items without reason text, preventing PTY input leakage, and honoring result-specific focus destinations ([ADR 0069](./adr/0069-command-palette-source-aware-availability-and-focus.md)).
- **Relationships:**
  - belongs to Application UI Composition

### Terminal Theme
- **Definition:** Terminal-only color scheme independent of `Application Appearance Mode`; theme changes must not recolor chrome, buttons, or rail ([ADR 0058](./adr/0058-terminal-themes-separate-from-application-appearance.md)).

### Application Appearance Mode
- **Definition:** Application-wide chrome and overlay appearance boundary separate from `Terminal Theme` and compositor tint: built-in presets (`system` default, `dark`, `light`, `high-contrast`), Windows accessibility fallbacks (`reduced_transparency`, `reduced_motion`, high-contrast auto-detection with explicit overrides), live `[appearance]` TOML reload, and non-persisting runtime `Command Palette` overrides ([ADR 0058](./adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0070](./adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0121](./adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).
- **Relationships:**
  - references Native Glass Material
  - references Windows Acrylic Backdrop
  - references Command Palette

### Harbor Server
- **Definition:** Resident Windows background daemon (`harbor-server.exe`) owning `harbor-pty` child processes, VT parsing, `harbor-terminal` screen/scrollback state, `TabManager` tab/pane topology, config watching/reload, and `System Tray Host`, persisting across frontend window close until explicitly exited ([ADR 0115](./adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
- **Synonyms:** harbor-server, Terminal Daemon, Resident Tray Daemon
- **Relationships:**
  - references Terminal
  - contains System Tray Host
  - communicates with Harbor Client
  - depends on Local IPC Transport

### Harbor Client
- **Definition:** Thin Windows frontend (`harbor.exe`) owning OS window management, `harbor-widget`/`wgpu` rendering of server snapshots and deltas, input capture, and host-side UI effects while attaching to `Harbor Server` and releasing GPU resources when closed ([ADR 0115](./adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
- **Synonyms:** harbor, Frontend Client
- **Relationships:**
  - communicates with Harbor Server
  - depends on Local IPC Transport
  - depends on Runtime Host

### Local IPC Transport
- **Definition:** Local Windows Named Pipe (`harbor-ipc`) connecting `Harbor Client` and `Harbor Server`, scoped per user and additionally isolated by install directory when `Portable Distribution Mode` (`harbor.portable`) is active, by canonical executable directory for non-portable debug builds, or by explicit named-instance (`--instance` / `HARBOR_INSTANCE`) and raw-pipe (`--pipe` / `HARBOR_IPC_PIPE`) overrides ([ADR 0115](./adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0131](./adr/0131-dev-and-named-instance-server-isolation.md)).
- **Relationships:**
  - references Portable Distribution Mode

### System Tray Host
- **Definition:** `Harbor Server`-owned Windows notification area icon and menu controller staying resident even at zero active sessions, focusing/launching `Harbor Client`, opening tabs, and triggering explicit server shutdown, with distinct tray identification for portable and dev/named instances ([ADR 0115](./adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0131](./adr/0131-dev-and-named-instance-server-isolation.md)).
- **Relationships:**
  - belongs to Harbor Server
  - references Harbor Client

### Attention Navigation
- **Definition:** Server-tracked per-pane attention state triggered on a non-focused pane by `OSC 7501` `waiting_input` or `error`, an `OSC 9`/`OSC 777` notification, or `OSC 9;4` `error`/`paused`, and cleared when the pane is focused or activated. Exposed via `app.next-attention-pane` (default `Ctrl+Shift+A`) cycling pending-attention panes in tab-rail + pane order and auto-expanding collapsed `Tab Group`s containing the target tab ([ADR 0127](./adr/0127-agent-progress-status-notifications-and-attention-navigation.md)).
- **Relationships:**
  - references Tab Group
  - references Application Keybindings
  - references Harbor Server

### Floating Scratchpad Terminal
- **Definition:** Single window-wide `ServerSession` owned by `Harbor Server` outside `tabs` and `rail_order`, rendered in a dedicated `Portal` layer above the workspace/tab rail and below `PopupSlot` modals with `Native Glass Material`, drag/resize, outside-click collapse, `Esc` pass-through, default `Ctrl+Shift+J` toggle, and lossless Promote-to-Tab transfer ([ADR 0137](./adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)). When minimized while alive, it shows an on-demand bottom-right (`End, End`) corner pill reusing the `Hidden` Tab Rail idle-ghost fade and is excluded from cold-start `Workspace Session Persistence`. Expanded scratchpads support isolated `CurrentPane` scrollback search (`ScratchpadController` + `ServerWorkspace::scratchpad_search`) outside `PopupSlot` as an adaptive top-right overlay inside the floating window (reusing `SearchQuery`/`SearchMatches` by `session_id` without disturbing main-workspace search, returning focus to the scratchpad PTY on close, and auto-closing/clearing highlights on minimize, close, promote, or reset).
- **Relationships:**
  - belongs to Harbor Server
  - depends on Portal
  - references Native Glass Material
  - references Workspace Session Persistence
  - references Application Keybindings

### CLI Control Plane
- **Definition:** Scriptable `harbor.exe ctl` subcommand suite (`ls`, `new`, `split`, `send`, `capture`, `focus`, with `--json` output) issuing non-displacing one-shot `ConnectMode::Control` requests over `Local IPC Transport` (`harbor-ipc` v19) to manage regular tabs, groups, and panes without starting `Harbor Server` or spawning a GUI window ([ADR 0139](./adr/0139-cli-control-plane-over-harbor-ipc.md)). Uses `HARBOR_PANE_ID` child-PTY injection for default targeting, surgical single-pane `send` ignoring `Broadcast Input` and paste confirmation, strictly read-only plain-text `capture`, and excludes `Floating Scratchpad Terminal` in v1.
- **Synonyms:** harbor ctl
- **Relationships:**
  - belongs to Harbor Client
  - communicates with Harbor Server
  - depends on Local IPC Transport
  - references Broadcast Input
  - references Floating Scratchpad Terminal
