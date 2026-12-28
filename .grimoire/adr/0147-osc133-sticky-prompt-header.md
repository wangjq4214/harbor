# OSC 133 Sticky Prompt Header

**Status:** Proposed
**Date:** 2026-12-27
**Applies to:** `crates/harbor-terminal/src/command_tracker.rs`, `crates/harbor-terminal/src/sticky_geometry.rs`, `crates/harbor-terminal/src/render/sticky_header.rs`, `crates/harbor-terminal/src/render/pipeline.rs`, `crates/harbor-terminal/src/pointer.rs`, `crates/harbor-ipc/src/protocol/projection.rs`, `crates/harbor-app/src/terminal_view.rs`
**Enforced by:** `crates/harbor-terminal/src/command_tracker.rs`, `crates/harbor-terminal/src/sticky_geometry.rs`, `crates/harbor-terminal/src/render/pipeline/tests/gpu.rs`, `crates/harbor-ipc/src/codec/tests.rs`, `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-app/src/terminal_view/tests.rs`
**Revisit when:** Sticky prompt header adds config.toml toggles, live-tail pinning, or execution duration badges (#315).
**Extends:** [ADR 0042](./0042-content-anchors-and-buffer-specific-resize.md), [ADR 0045](./0045-gpu-independent-terminal-core-boundary.md), [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md), [ADR 0102](./0102-buffer-local-alternate-screen-ownership.md), [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md), [ADR 0137](./0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md), [ADR 0146](./0146-osc133-scrollbar-command-marks-and-failed-navigation.md)

## Context

GitHub Issue [#314](https://github.com/wangjq4214/harbor/issues/314) (parent [#271](https://github.com/wangjq4214/harbor/issues/271)) builds on Harbor's existing primary-buffer `OSC 133` prompt tracking so users keep command context visible when scrolled deep inside a long command's output.

Existing repository boundaries constrain the design:

1. **Bounded primary-buffer command tracking:** `harbor-terminal`'s `CommandTracker` retains up to `256` primary-buffer `CommandRecord` entries backed by `ContentAnchor` ([ADR 0042](./0042-content-anchors-and-buffer-specific-resize.md), [ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md)), isolated from the alternate screen ([ADR 0102](./0102-buffer-local-alternate-screen-ownership.md)), and tracks `Prompting`, `Running`, and `Finished(Option<i32>)` states without non-standard shell wrappers.
2. **Terminal rendering ownership and theme separation:** `harbor-terminal` owns the GPU-independent terminal core ([ADR 0045](./0045-gpu-independent-terminal-core-boundary.md)) as well as `TerminalRenderPipeline` and `PointerInteraction`, receiving the active terminal `Palette` through `TerminalAppearance`. [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md) keeps `Terminal Theme` colors separate from `Application Appearance Mode` chrome tokens, and `harbor-app-ui` already hosts top-centered pane overlays (`PaneHoverPill`, broadcast warning banner, search bar) above panes and the `Floating Scratchpad Terminal` ([ADR 0137](./0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)).
3. **Shared command focus and client-server IPC:** [ADR 0146](./0146-osc133-scrollbar-command-marks-and-failed-navigation.md) established shared `focused_command_id` across prompt navigation, failed-command navigation, scrollbar mark clicks, `shell.copy-command-output`, and `shell.open-output-in-editor`, with `harbor-ipc` currently at `PROTOCOL_VERSION = 25` ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)).

## Decision

1. **Terminal-layer pinned cell-row overlay (`harbor-terminal`):**
   - Render the sticky prompt header inside `harbor-terminal`'s `TerminalRenderPipeline` by pinning actual primary-buffer terminal cell rows at the top of the viewport, preserving ANSI SGR colors, decorations, terminal font metrics, Nerd Font icons, and emoji sequences.
   - Do not alter PTY grid `rows`/`cols` or trigger resize/reflow, keep colors bound to the active `Terminal Theme` `Palette` (independent of `Application Appearance Mode` chrome tokens per [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md)), and share the same behavior across regular panes, split panes, and `Floating Scratchpad Terminal` ([ADR 0137](./0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)).

2. **Scrollback-only primary-buffer activation with a 2-row cap:**
   - Show the sticky prompt header strictly on the primary buffer when scrolled up (`view_offset > 0 && !is_alt`) and a tracked `OSC 133` command's prompt has scrolled above the viewport top while the viewport top row lies within that command's output.
   - Cap pinned content at at most `2` rows to support multi-line prompts (e.g., Starship, Oh My Posh), and hide automatically when the viewport is too short.
   - Keep the header hidden on the alternate screen ([ADR 0102](./0102-buffer-local-alternate-screen-ownership.md)), at `view_offset == 0`, and for ordinary shells without `OSC 133` markers; do not rely on non-standard shell wrappers.

3. **Clickable jump-to-prompt with no new `config.toml` toggle in v1:**
   - Handle left-clicks on the sticky prompt header in `harbor-terminal` (`PointerInteraction`) to jump back to that command's prompt anchor (suppressing scroll snap when `view_offset > 0`) and update `focused_command_id`, sharing focus state with scrollbar marks ([ADR 0146](./0146-osc133-scrollbar-command-marks-and-failed-navigation.md)), `PreviousPrompt`/`NextPrompt`, `PreviousFailedCommand`/`NextFailedCommand`, `CopyCommandOutput`, and `OpenOutputInEditor`.
   - Do not add `config.toml` visibility toggles in v1.

4. **Client-server IPC protocol v26 (`25 -> 26`):**
   - Bump `harbor-ipc` `PROTOCOL_VERSION` from `25` to `26` ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)).
   - Carry bounded sticky prompt header rows (at most `2` rows) on `TerminalProjectionDto` / `TerminalProjection` across full snapshots, incremental delta updates, and detach/reattach `WorkspaceSnapshot`.

## Alternatives Rejected

- **Widget-layer floating glass/chrome header bar in `harbor-app-ui`:** Rejected because extracting plain text drops prompt ANSI styling, Nerd Font/emoji rendering, and monospace grid alignment, and adds layout competition with pane hover pills, broadcast warnings, and search overlays.
- **Pinning during live bottom-of-buffer output (`view_offset == 0`) or unconditionally truncating multi-line prompts to 1 row:** Rejected to avoid obscuring live output when not reviewing scrollback and to preserve multi-line prompt context.
- **Visual-only sticky header without click-to-jump or adding a `config.toml` toggle in v1:** Rejected so users can jump straight back to the pinned command consistently with [ADR 0146](./0146-osc133-scrollbar-command-marks-and-failed-navigation.md) while keeping v1 free of extra configuration surface.
- **Non-standard shell wrappers:** Rejected per Issue [#314](https://github.com/wangjq4214/harbor/issues/314) to avoid breaking ordinary shells without `OSC 133`.

## Consequences

- Users retain full-fidelity command context when reviewing long outputs in scrollback without PTY resize churn, extra configuration surface, or impact on ordinary shells without `OSC 133`.
- `harbor-ipc` `PROTOCOL_VERSION` bumps from `25` to `26`, requiring matching `harbor` and `harbor-server` builds.
- Optional `config.toml` toggles, live-tail pinning, or pairing with execution duration badges (Issue [#315](https://github.com/wangjq4214/harbor/issues/315)) remain additive follow-ups if needed.
