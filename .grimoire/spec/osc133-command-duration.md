# OSC 133 Per-Command Execution Duration

**Updated:** 2026-12-31
**Sources:** [Issue #315](https://github.com/wangjq4214/harbor/issues/315) (Parent: [Issue #271](https://github.com/wangjq4214/harbor/issues/271)), User clarification conversation (2026-12-31, A1-A4), [command_tracker.rs](../../crates/harbor-terminal/src/command_tracker.rs), [shell_integration.rs](../../crates/harbor-terminal/src/screen/shell_integration.rs), [handlers.rs](../../crates/harbor-terminal/src/parser/handlers.rs), [types.rs](../../crates/harbor-terminal/src/types.rs), [update.rs](../../crates/harbor-terminal/src/update.rs), [projection.rs](../../crates/harbor-terminal/src/terminal/projection.rs), [pipeline.rs](../../crates/harbor-terminal/src/render/pipeline.rs), [sticky_header.rs](../../crates/harbor-terminal/src/render/sticky_header.rs), [sticky_geometry.rs](../../crates/harbor-terminal/src/sticky_geometry.rs), [text_overlay.rs](../../crates/harbor-terminal/src/render/text_overlay.rs), [lib.rs](../../crates/harbor-ipc/src/lib.rs), [projection.rs](../../crates/harbor-ipc/src/protocol/projection.rs), [topology.rs](../../crates/harbor-ipc/src/protocol/topology.rs), [session.rs](../../crates/harbor-server/src/workspace/session.rs), [tabs.rs](../../crates/harbor-server/src/workspace/tabs.rs), [tab_model.rs](../../crates/harbor-app/src/tab_model.rs), [items.rs](../../crates/harbor-app-ui/src/tab_rail/items.rs), [0090-osc133-sticky-prompt-header.md](./0090-osc133-sticky-prompt-header.md)
**ADRs:** [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md), [ADR 0146](../adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md), [ADR 0147](../adr/0147-osc133-sticky-prompt-header.md)

## Requirements

1. **Primary-buffer OSC 133 duration tracking in `harbor-terminal`:**
   - Track per-command execution duration from standard `OSC 133;C` (`CommandExecuted`) to `OSC 133;D` (`CommandFinished`) state transitions inside `CommandTracker` ([command_tracker.rs](../../crates/harbor-terminal/src/command_tracker.rs)) without relying on non-standard shell wrappers; ordinary shells without `OSC 133` remain unaffected.
   - Keep all timing state and projection GPU-independent in `harbor-terminal` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)), strictly scoped to the primary screen buffer with the existing `256`-record cap and `ContentAnchor` lifecycle ([ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md)), isolated from the alternate screen ([ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md)), and cleared cleanly on `RIS` / `reset_shell_integration` or record eviction.
   - Track **completed commands only**: compute duration upon `OSC 133;D` and do **not** run live periodic timers or 1 Hz redraws while a command is `Running` (zero background timer or IPC wakeup overhead).
   - *(Explicit assumption)* Capture a monotonic `Instant` timestamp on `OSC 133;C` (with deterministic timestamp-injection seams for unit tests) and compute elapsed duration via `saturating_duration_since` on `OSC 133;D`, storing millisecond-granularity duration while preserving sub-millisecond completion as `<1ms`. If `OSC 133;D` arrives without a matching `OSC 133;C`, or if `RIS` resets shell integration mid-command, record no duration (`None`) rather than fabricating one.

2. **Display of all completed commands with compact formatting and zero v1 config surface:**
   - Display duration for **all** completed commands (no minimum duration threshold hiding fast commands) and do **not** add new `config.toml` toggles or threshold keys in v1 (consistent with [ADR 0146](../adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md) and [ADR 0147](../adr/0147-osc133-sticky-prompt-header.md)).
   - *(Explicit assumption)* Format durations compactly for terminal and tooltip readability: `<1ms` for `< 1ms`, `<N>ms` for `1ms..=999ms`, `<S.T>s` (1 decimal place, e.g. `1.2s`) for `1s..60s`, `<M>m <SS>s` (e.g. `2m 05s`) for `1m..60m`, and `<H>h <MM>m` (e.g. `1h 05m`) for `>= 60m`.

3. **Three display surfaces without altering PTY geometry or cell contents:**
   - **Inline prompt-row right-aligned pill (`harbor-terminal::render`):** For each visible completed `OSC 133` command in the primary-buffer viewport/scrollback, render a compact right-aligned duration pill on the right edge of its prompt row inside `TerminalRenderPipeline` ([pipeline.rs](../../crates/harbor-terminal/src/render/pipeline.rs)) using the terminal monospace font/atlas (`SharedTerminalRenderResources`) and active `Terminal Theme` `Palette` (independent of `Application Appearance Mode` per [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md)). Never alter PTY `rows`/`cols`, `Cell` storage, text selection, copied text, or reflow.
   - **Sticky Prompt Header right-aligned pill (`harbor-terminal::render::sticky_header`):** When the sticky prompt header ([0090-osc133-sticky-prompt-header.md](./0090-osc133-sticky-prompt-header.md), [ADR 0147](../adr/0147-osc133-sticky-prompt-header.md)) is active for a completed command, render that command's duration pill on the right edge of the sticky header's top row (leaving the scrollbar track unobstructed and preserving click-to-jump and hover isolation). Omit the pill while the pinned command is still `Running` or has no recorded duration.
   - **Tab Rail tooltip (`harbor-app-ui::tab_rail::items`):** Include the focused pane's latest completed command duration in the Tab Rail tab tooltip ([items.rs](../../crates/harbor-app-ui/src/tab_rail/items.rs)) alongside existing title/exit-code information without expanding the 20x20dp rail icon badges. *(Explicit assumption)* Format tooltip text as `"{title} ({duration})"` when finished with exit `0` or no exit code, and `"{title} (exit {code} · {duration})"` when finished with a nonzero exit code (omitting duration while `Running`, when no duration was measured, or when overridden by active `OSC 7501` `program_status` where no exit-code tooltip is shown so existing `OSC 7501` tooltip behavior remains intact).
   - *(Explicit assumption)* **Non-overlap & scrollbar clearance guard:** Place terminal-layer pills strictly to the left of the visible scrollbar track and hide an inline prompt-row pill (or sticky-header pill) automatically when non-blank cells on that row encroach into the pill's horizontal span (plus a small column gap), ensuring terminal prompt/command text is never obscured.
   - Share identical terminal-layer behavior across regular panes, split panes, and the `Floating Scratchpad Terminal` ([ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)); hide all terminal-layer duration pills on the alternate screen ([ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md)), when `OSC 133` markers are absent, or after prompt anchors are evicted or cleared (`ClearScrollback` / `RIS`).

4. **Client-server IPC v32 (`31 -> 32`) synchronization and detach/reattach preservation:**
   - Bump `harbor-ipc` `PROTOCOL_VERSION` from `31` to `32` ([lib.rs](../../crates/harbor-ipc/src/lib.rs), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
   - Synchronize per-command duration state across full snapshots, incremental delta updates, and detach/reattach `WorkspaceSnapshot`:
     - *(Explicit assumption)* Carry bounded visible-viewport completed command duration descriptors on `TerminalProjection` ([update.rs](../../crates/harbor-terminal/src/update.rs)) / `TerminalProjectionDto` ([projection.rs](../../crates/harbor-ipc/src/protocol/projection.rs)) (at most `snapshot.rows` entries, capped at `256`, carrying visible `row`, duration, and pass/fail/neutral status; reject out-of-range `row >= snapshot.rows` or count `> 256` on decode with `IpcError::Codec`).
     - *(Explicit assumption)* Extend `StickyPromptHeader` ([types.rs](../../crates/harbor-terminal/src/types.rs)) / `StickyPromptHeaderDto` ([projection.rs](../../crates/harbor-ipc/src/protocol/projection.rs)) with optional completed duration metadata (`Option<Duration>` / `Option<u64>` ms) for the pinned command.
     - *(Explicit assumption)* Carry optional latest completed command duration on `TabSummaryDto` / `ScratchpadSummaryDto` ([topology.rs](../../crates/harbor-ipc/src/protocol/topology.rs)) and `TabSnapshot` ([tab_model.rs](../../crates/harbor-app/src/tab_model.rs)) so Tab Rail tooltips stay synchronized and survive client detach/reattach.
   - Invalidate terminal render state cleanly when visible command durations, sticky header duration, viewport geometry, or `Terminal Theme` `Palette` change.

5. **Bilingual documentation and verification gates:**
   - Update `docs/terminal/vt.md` and `docs/zh-CN/terminal/vt.md` in lockstep ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)).
   - Satisfy [Issue #315](https://github.com/wangjq4214/harbor/issues/315) verification gates: `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (including `scripts/docs/check_docs.py` and `scripts/ci/check_layout.py`), WARP GPU tests (`$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`), and interactive Windows GUI/GPU verification evidence.

## Solution

Record monotonic command start/end timestamps in `harbor-terminal`'s `CommandTracker`, project bounded duration metadata across `TerminalProjection` and `harbor-ipc` v32, and render non-mutating right-aligned pills inside the terminal pipeline and sticky prompt header alongside Tab Rail tooltip formatting:

- **Timing core (`harbor-terminal`):** Record a monotonic `Instant` on `OSC 133;C` and compute elapsed duration on `OSC 133;D` inside `CommandTracker` ([command_tracker.rs](../../crates/harbor-terminal/src/command_tracker.rs)) and `Screen::shell_integration` ([shell_integration.rs](../../crates/harbor-terminal/src/screen/shell_integration.rs)), preserving deterministic test injection, primary-buffer isolation, `256`-record eviction, and `RIS` cleanup. Provide a shared compact duration formatter (`<1ms`, `ms`, `s`, `m s`, `h m`).
- **IPC v32 synchronization (`harbor-ipc` / `harbor-server`):** Bump `PROTOCOL_VERSION` from `31` to `32`, carry bounded visible-row duration descriptors on `TerminalProjectionDto`, optional completed duration on `StickyPromptHeaderDto`, and optional latest completed duration on `TabSummaryDto` / `ScratchpadSummaryDto` across full snapshots, deltas, and detach/reattach `WorkspaceSnapshot`.
- **Terminal-layer pill overlays (`harbor-terminal::render`):** Draw right-aligned monospace pills in `TerminalRenderPipeline` ([pipeline.rs](../../crates/harbor-terminal/src/render/pipeline.rs)) and `StickyHeader` ([sticky_header.rs](../../crates/harbor-terminal/src/render/sticky_header.rs)) using `SharedTerminalRenderResources` and the active `Terminal Theme` `Palette` (following the overlay pattern in [text_overlay.rs](../../crates/harbor-terminal/src/render/text_overlay.rs) and geometry helpers in [sticky_geometry.rs](../../crates/harbor-terminal/src/sticky_geometry.rs)). Enforce scrollbar clearance and hide pills whenever non-blank row content encroaches.
- **Tab Rail tooltip (`harbor-app` / `harbor-app-ui`):** Expose latest completed duration on `TabSnapshot` ([tab_model.rs](../../crates/harbor-app/src/tab_model.rs)) and include it in the Tab Rail tooltip ([items.rs](../../crates/harbor-app-ui/src/tab_rail/items.rs)) without changing rail badge dimensions.

Note on existing ADRs: [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md) originally avoided per-row terminal indicators and listed "OSC 133 command tracking alters terminal cell row rendering" as its revisit trigger, while [ADR 0147](../adr/0147-osc133-sticky-prompt-header.md) listed "execution duration badges (#315)" as its revisit trigger. This design satisfies both cleanly by keeping PTY grid geometry and `Cell` storage strictly untouched and painting non-mutating right-aligned overlays only inside trailing empty space.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| OSC 133 timing capture | `ScreenHandler` / `Screen::shell_integration` -> `CommandTracker` | Primary-buffer `ShellIntegrationMarker` (`C` / `D`) and monotonic timestamp (injectable for tests) | Elapsed completion duration per `CommandRecord` (or `None` when missing `C`, still `Running`, reset by `RIS`, or evicted); zero periodic timers |
| Duration formatting & viewport projection | `CommandTracker` / `Screen` -> `TerminalProjection` | Retained `<= 256` records, `ContentProjection`, visible viewport bounds, `is_alt` | Bounded visible-row duration descriptors (`<= snapshot.rows`, `<= 256`), optional `StickyPromptHeader` duration, and latest completed command duration; shared compact formatter |
| Client-server IPC v32 sync | `harbor-server` -> `harbor-ipc` v32 -> `harbor` client | Duration descriptors on `TerminalProjectionDto`, optional duration on `StickyPromptHeaderDto`, latest duration on `TabSummaryDto` / `ScratchpadSummaryDto` | Validated duration state across snapshots, incremental deltas, and detach/reattach `WorkspaceSnapshot`; rejects `row >= snapshot.rows` or count `> 256` with `IpcError::Codec` |
| Terminal-layer pill rendering | `TerminalProjection` -> `TerminalRenderPipeline` & `StickyHeader` | Visible duration descriptors, sticky header duration, active `Terminal Theme` `Palette`, `RenderViewport`, scrollbar width, row cells | Non-mutating right-aligned monospace pills with scrollbar clearance and non-overlap hiding; invalidated on duration, sticky header, viewport, or palette change |
| Tab Rail tooltip projection | `ServerWorkspace` ([tabs.rs](../../crates/harbor-server/src/workspace/tabs.rs)) -> `TabSnapshot` -> `harbor-app-ui::tab_rail::items` | Focused pane latest completed `CommandStatus` and optional duration | Tooltip displaying `"{title} ({duration})"` or `"{title} (exit {code} · {duration})"` without altering 20x20dp icon badges |

## End-to-End Tests

### Completed command timing capture and compact formatting
- **Given:** A primary-screen session emitting `OSC 133;A`, prompt text, `OSC 133;B`, `OSC 133;C`, and later `OSC 133;D;0` (or `OSC 133;D;2`) across durations covering `<1ms`, `42ms`, `1.2s`, `2m 05s`, and `1h 05m`.
- **When:** Each command completes and the terminal and Tab Rail render.
- **Then:** Each visible prompt row shows a compact right-aligned pill matching `<1ms` / `42ms` / `1.2s` / `2m 05s` / `1h 05m`, and the Tab Rail tooltip displays `"{title} ({duration})"` for exit `0`/omitted exit code or `"{title} (exit 2 · {duration})"` for nonzero exit status.

### Running commands, missing C marker, non-OSC-133 shells, and alt-screen isolation
- **Given:** (a) A command that received `OSC 133;C` without `D`, (b) an `OSC 133;D;0` without a preceding `C`, (c) an ordinary shell with no `OSC 133` markers, or (d) an alternate-screen TUI application.
- **When:** Time advances while running or after the marker/TUI renders.
- **Then:** No live ticking timer or 1 Hz redraw occurs in (a), no fabricated duration appears in (b), ordinary shells show no duration pills or extra tooltip text in (c), and alternate-screen apps hide all duration pills in (d).

### Sticky Prompt Header duration pill and click-to-jump preservation
- **Given:** A primary-screen session with a completed `OSC 133` command whose long output is scrolled up (`view_offset > 0`) so the sticky prompt header is active.
- **When:** The sticky prompt header renders and the user clicks it or scrolls the scrollbar.
- **Then:** The completed command's duration pill renders on the right edge of the sticky header's top row without obstructing the scrollbar track; clicking the sticky header still jumps to the prompt anchor and updates `focused_command_id`; a still-running pinned command shows no duration pill.

### Non-overlap guard, reflow reprojection, and cleanup
- **Given:** A visible completed `OSC 133` command whose prompt row is wide enough to encroach on the right-edge pill span (or the window is resized narrow), followed by resizing wider, scrolling back, history eviction, `ClearScrollback`, or `RIS`.
- **When:** The user selects/copies the prompt row, resizes the viewport, or clears/resets the buffer.
- **Then:** The pill hides cleanly whenever row content encroaches into its horizontal span (plus column gap), PTY `rows`/`cols` and copied/selected text never include pill text, resize/reflow reprojects pills to updated prompt rows, and eviction/`ClearScrollback`/`RIS` removes stale durations without dangling pills.

### Terminal theme live updates
- **Given:** Visible inline prompt-row and sticky-header duration pills rendered under an active `Terminal Theme` `Palette`.
- **When:** The user switches the active `Terminal Theme` `Palette`.
- **Then:** Pill colors update immediately from the new terminal `Palette` without recoloring `Application Appearance Mode` chrome tokens or altering Tab Rail badge sizing.

### Client-server IPC v32 detach/reattach, codec validation, and Floating Scratchpad parity
- **Given:** A live `harbor-server` regular pane or `Floating Scratchpad Terminal` with completed `OSC 133` commands (both inline and inside an active sticky prompt header).
- **When:** A client detaches and reattaches, receives incremental deltas, or decodes a malformed projection DTO (`row >= snapshot.rows` or duration count `> 256`).
- **Then:** Both regular panes and the scratchpad restore inline, sticky-header, and Tab Rail tooltip durations faithfully on `WorkspaceSnapshot` and deltas; malformed DTOs are rejected with `IpcError::Codec`.

## Decisions

- **Choice:** Display completed command durations on all three surfaces: inline prompt-row right-aligned pills, Sticky Prompt Header right-aligned pill, and Tab Rail tooltip, without modifying PTY grid rows/columns or cell storage.
  - **Reason/source:** Confirmed by user (2026-12-31, A1); [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0058](../adr/0058-terminal-themes-separate-from-application-appearance.md), [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0147](../adr/0147-osc133-sticky-prompt-header.md).
- **Choice:** Track and display **completed commands only** (computed on `OSC 133;D`), with no live 1 Hz timer or periodic redraws while a command is `Running`.
  - **Reason/source:** Confirmed by user (2026-12-31, A2); keeps runtime scheduling and IPC traffic at zero overhead for running commands.
- **Choice:** Display duration for all completed commands using compact formatting (`<1ms`, `ms`, `s`, `m s`, `h m`), with no new `config.toml` toggle or minimum-duration threshold in v1.
  - **Reason/source:** Confirmed by user (2026-12-31, A3); matches the zero-config v1 posture of [ADR 0146](../adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md) and [ADR 0147](../adr/0147-osc133-sticky-prompt-header.md).
- **Choice:** Capture requirements in this living spec (`.grimoire/spec/osc133-command-duration.md`) without splitting into multiple tickets.
  - **Reason/source:** Confirmed by user (2026-12-31, A4).
- **Choice:** *(Explicit assumption)* Capture a monotonic `Instant` on `OSC 133;C` (with deterministic test injection) and compute `saturating_duration_since` on `OSC 133;D` at millisecond granularity, recording `None` when `C` is missing or shell integration resets mid-command.
  - **Reason/source:** Prevents wall-clock skew, keeps tests deterministic, and avoids fabricating misleading durations.
- **Choice:** *(Explicit assumption)* Format durations as `<1ms`, `<N>ms`, `<S.T>s`, `<M>m <SS>s`, and `<H>h <MM>m`, and Tab Rail tooltips as `"{title} ({duration})"` or `"{title} (exit {code} · {duration})"` (leaving `OSC 7501` tooltip behavior intact).
  - **Reason/source:** Provides concise, consistent duration text across narrow terminal rows and Tab Rail tooltips.
- **Choice:** *(Explicit assumption)* Guard terminal-layer pills with scrollbar clearance and automatic hiding whenever non-blank row content encroaches into the pill's horizontal span (plus a small column gap).
  - **Reason/source:** Guarantees pills never cover user prompt text, command lines, or the visible scrollbar track.
- **Choice:** *(Explicit assumption)* Bump `harbor-ipc` `PROTOCOL_VERSION` from `31` to `32` with bounded visible-row duration descriptors (`<= snapshot.rows`, `<= 256`), optional `StickyPromptHeader` duration, and optional latest completed duration on `TabSummaryDto` / `ScratchpadSummaryDto` (and `TabSnapshot`).
  - **Reason/source:** Preserves full duration parity across incremental deltas, detach/reattach, and `Floating Scratchpad Terminal` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)).

## Test Plan

- **Unit & integration tests:**
  - `harbor-terminal`:
    - `CommandTracker` / `Screen` timing capture with injected timestamps (`<1ms`, `ms`, `s`, `m s`, `h m` formatting, `Running` has no duration, `D` without `C` yields `None`, `RIS` / `reset_shell_integration` clears timing, `256`-record eviction drops stale durations, alt-screen isolation).
    - Visible-row projection (`view_offset == 0`, scrolled back, `is_alt`, non-OSC-133, resize/reflow reprojection, `ClearScrollback`), `StickyPromptHeader` duration propagation (completed vs. running vs. missing `C`), and non-overlap / scrollbar-clearance layout checks.
    - Verification that pill rendering never alters PTY `rows`/`cols`, `Cell` contents, selection, or copied text.
  - `harbor-ipc`: `PROTOCOL_VERSION == 32` check, round-trip codec tests for visible-row duration descriptors, `StickyPromptHeaderDto` duration, and `TabSummaryDto` / `ScratchpadSummaryDto` duration, plus rejection of `row >= snapshot.rows` or count `> 256` (`IpcError::Codec`).
  - `harbor-server`: propagation of inline/sticky/latest completed duration across full snapshots, incremental deltas, detach/reattach `WorkspaceSnapshot`, and `Floating Scratchpad Terminal` (including `RIS` clearing).
  - `harbor-app-ui`: Tab Rail tooltip formatting tests (`exit 0`, omitted exit code, nonzero exit code, `Running`, missing duration, and `OSC 7501` interaction).
- **GPU tests:**
  - `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1` covering inline prompt-row pills, sticky-header duration pill, scrollbar clearance, non-overlap hiding, and `Terminal Theme` palette updates.
- **Quality gates:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (runs `scripts/docs/check_docs.py` and `scripts/ci/check_layout.py`)
- **Interactive Windows GUI/GPU verification:**
  - Real `pwsh` session with `OSC 133` running both fast (`<1ms`/`ms`) and slower (`Start-Sleep`) commands: verify inline right-aligned pills, Tab Rail tooltip text, scroll-up into Sticky Prompt Header pill, scrollbar clearance, narrow-window non-overlap hiding, theme switching, and copy/selection cleanliness.
  - Verify ordinary `cmd` without `OSC 133` and alternate-screen TUIs show no duration pills.

## Out of Scope

- Live ticking elapsed timers or 1 Hz redraws for currently running commands (`OSC 133;C` without `D`).
- Non-standard shell wrappers or shell-specific prompt hooks that break ordinary shells without `OSC 133`.
- New `config.toml` visibility toggles, custom duration colors, or minimum-duration threshold settings in v1.
- Warp-style per-command boxed card borders, left-side gutter columns, or PTY grid geometry alterations.
- Scrollbar mark hover tooltips or `harbor ctl ls` schema extensions in v1.

## Future Evolution

- Optional `config.toml` toggle or minimum-duration threshold (for example hiding sub-second commands) if users ask to reduce visual noise on fast commands.
- Optional live elapsed timer for long-running commands (`>= 1s`) using client-local ticking or bounded scheduler deadlines.
- Surfacing per-command duration inside scrollbar mark hover tooltips ([ADR 0146](../adr/0146-osc133-scrollbar-command-marks-and-failed-navigation.md) revisit trigger) or `harbor ctl ls --json`.
