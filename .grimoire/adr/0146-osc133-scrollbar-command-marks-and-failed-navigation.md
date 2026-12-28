# OSC 133 Scrollbar Command Marks and Failed-Command Navigation

**Status:** Active
**Date:** 2026-12-26
**Applies to:** `crates/harbor-terminal/src/command_tracker.rs`, `crates/harbor-terminal/src/scrollbar_geometry.rs`, `crates/harbor-terminal/src/render/scrollbar.rs`, `crates/harbor-app/src/command/registry.rs`
**Enforced by:** `crates/harbor-terminal/tests/command_workflows.rs`, `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-app-ui/src/workspace/tests/terminal_actions.rs`
**Revisit when:** Scrollbar marks add config.toml toggles, custom non-palette colors, or mark hover tooltips.
**Extends:** [ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0042](./0042-content-anchors-and-buffer-specific-resize.md), [ADR 0045](./0045-gpu-independent-terminal-core-boundary.md), [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md), [ADR 0069](./0069-command-palette-source-aware-availability-and-focus.md), [ADR 0102](./0102-buffer-local-alternate-screen-ownership.md), [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md)

## Context

GitHub Issue [#313](https://github.com/wangjq4214/harbor/issues/313) (parent [#271](https://github.com/wangjq4214/harbor/issues/271)) builds on Harbor's existing primary-buffer `OSC 133` prompt tracking so users can immediately spot passing and failing commands in long scrollback buffers and jump directly to failures.

Existing repository boundaries constrain the design:

1. **Bounded primary-buffer command tracking:** `harbor-terminal`'s `CommandTracker` already retains up to `256` primary-buffer `CommandRecord` entries backed by `ContentAnchor` ([ADR 0042](./0042-content-anchors-and-buffer-specific-resize.md), [ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md)), isolated from the alternate screen ([ADR 0102](./0102-buffer-local-alternate-screen-ownership.md)), and tracks `Prompting`, `Running`, and `Finished(Option<i32>)` states without non-standard shell wrappers.
2. **Terminal scrollbar ownership and theme separation:** Both GPU-independent scrollbar hit testing (`scrollbar_geometry` / `PointerInteraction`) and the `wgpu` `Scrollbar` renderer live inside `harbor-terminal` ([ADR 0045](./0045-gpu-independent-terminal-core-boundary.md)) and receive the active terminal `Palette` via `TerminalAppearance`. [ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md) separates `Terminal Theme` colors from `Application Appearance Mode` chrome tokens, and [ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md) avoids per-row gutter indicators in terminal cells.
3. **Command dispatch and client-server IPC:** `shell.previous-prompt`, `shell.next-prompt`, and `shell.copy-command-output` run as centralized `AppCommand` actions behind `Confirmation Input Gate` ([ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0069](./0069-command-palette-source-aware-availability-and-focus.md), [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md)). `harbor-ipc` is currently at `PROTOCOL_VERSION = 24` ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)) and does not yet synchronize projected scrollbar command marks or failed-command navigation messages.

## Decision

1. **Terminal-layer scrollbar pass/fail marks with `Terminal Theme` colors:**
   - Render pass (`Finished(Some(0))`) and fail (`Finished(Some(code != 0))`) marks directly on `harbor-terminal`'s `Scrollbar` track using the active terminal `Palette` ANSI green (`palette.normal[2]`) and ANSI red (`palette.normal[1]`).
   - Do not alter terminal cell rows, cross into `Application Appearance Mode` chrome tokens ([ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md)), add `config.toml` toggles in v1, or rely on non-standard shell wrappers.
   - Keep marks hidden when on the alternate screen, when there is no scrollback (`scroll_count == 0`), or when no `OSC 133` pass/fail records exist.

2. **Server-authoritative clickable scrollbar marks with fail-priority overlap resolution:**
   - Extend GPU-independent scrollbar hit testing (`scrollbar_geometry` / `PointerInteraction` in `harbor-terminal`) so left-clicking a mark on the scrollbar track jumps directly to that command's anchor and updates `focused_command_id`.
   - When dense marks overlap within a click hit target, prioritize failed marks over pass marks.
   - Preserve thumb dragging and unmarked-track page-up/page-down (`TrackBefore` / `TrackAfter`) behavior.

3. **Bidirectional failed-command navigation sharing `focused_command_id`:**
   - Register two commands: `shell.previous-failed-command` and `shell.next-failed-command` (`palette_visible = true`, default chord `None`, user-bindable via `[keybindings]`, [ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0069](./0069-command-palette-source-aware-availability-and-focus.md)).
   - Gate both commands with `AvailabilityPolicy::PrimaryScreen`, `Confirmation Input Gate` ([ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md)), and exact live `SessionId` checks.
   - Share `focused_command_id` with `shell.previous-prompt`, `shell.next-prompt`, and scrollbar mark clicks so `shell.copy-command-output` and `shell.open-output-in-editor` act on the navigated failed command.

4. **Client-server IPC protocol v25 (`24 -> 25`):**
   - Bump `harbor-ipc` `PROTOCOL_VERSION` from `24` to `25` ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)).
   - Carry bounded primary-buffer projected scrollbar command marks (at most `256` entries) in `TerminalProjectionDto` / `TerminalSnapshot` and add `ClientMessage::PreviousFailedCommand` and `ClientMessage::NextFailedCommand` with exact `SessionId` gating and detach/reattach preservation.

## Alternatives Rejected

- **Visual-only scrollbar marks without click-to-jump:** Rejected so users can jump straight to a visible failure on the scrollbar rather than only using palette/keybinding navigation.
- **Fixed chrome/appearance status colors or a new `config.toml` visibility toggle in v1:** Rejected to preserve `Terminal Theme` vs. `Application Appearance Mode` separation ([ADR 0058](./0058-terminal-themes-separate-from-application-appearance.md)) and keep v1 free of extra configuration surface.
- **Default `Ctrl+Alt+Up/Down` chords or single-direction-only failed navigation:** Rejected in favor of unbound-by-default bidirectional commands that stay palette-visible and user-bindable without claiming default chord slots.
- **Per-row terminal cell gutter indicators or non-standard shell wrappers:** Rejected per [ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md) and Issue [#313](https://github.com/wangjq4214/harbor/issues/313) to avoid altering terminal viewport geometry or breaking ordinary shells without `OSC 133`.

## Consequences

- Users gain immediate visual and clickable discovery of passed and failed commands plus bidirectional jump-to-failed navigation in long scrollback buffers, with zero impact on ordinary shells without `OSC 133`.
- `harbor-ipc` `PROTOCOL_VERSION` bumps from `24` to `25`, requiring matching `harbor` and `harbor-server` builds.
- Future `config.toml` visibility toggles or richer mark hover tooltips remain additive if requested later.
