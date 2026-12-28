# Shell Integration Command Anchors and Workflows

**Status:** Active
**Date:** 2026-12-15
**Applies to:** `crates/harbor-terminal/src/command_tracker.rs`, `crates/harbor-terminal/src/parser/osc133.rs`, `crates/harbor-server/src/workspace/`
**Enforced by:** `crates/harbor-terminal/tests/command_workflows.rs`, `crates/harbor-server/src/workspace/tests.rs`
**Revisit when:** OSC 133 command tracking alters terminal cell row rendering or expands past the 256-record primary-buffer cap.
**Extended by:** [ADR 0128](./0128-osc99-working-directory-and-active-pane-inheritance.md) (adds OSC 9;9 and prioritizes active-pane CWD over `[shell].directory` on splits and same-group new tabs).

## Context

Issue [#160](https://github.com/wangjq4214/harbor/issues/160) (`[N09]`) builds interactive user workflows on top of Harbor's existing OSC 7 (`WorkingDirectoryMetadata`) and OSC 133 (`ShellIntegrationMarker`) parsing. Previously, `harbor-terminal` emitted validated OSC 7/133 events and `TabSnapshot` retained only the latest single marker without bounded command history, reflow/eviction-safe command ranges, prompt navigation, single-command output copy, or server-side `SplitPane` OSC 7 directory inheritance.

At the same time, Harbor's architecture requires terminal command models to remain GPU-independent in `harbor-terminal` ([ADR 0045](./0045-gpu-independent-terminal-core-boundary.md)), preserve primary logical-anchor reflow vs. alternate-screen isolation ([ADR 0042](./0042-content-anchors-and-buffer-specific-resize.md), [ADR 0102](./0102-buffer-local-alternate-screen-ownership.md)), enforce strict untrusted-metadata rules for OSC 7 local directories ([ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md)), and synchronize actions and state cleanly across the `harbor-server`/`harbor` Named Pipe boundary ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)).

## Decision

1. **Primary-buffer bounded command-anchor model:** Track OSC 133 prompt/input/output/completion boundaries (`A`/`B`/`C`/`D`) strictly on the primary screen buffer using `ContentAnchor` ([ADR 0042](./0042-content-anchors-and-buffer-specific-resize.md)) so resize reflow updates logical projections and scrollback eviction or `RIS` invalidates stale anchors cleanly. Bound retained command records per session (256 records, oldest-first eviction) and isolate alternate-screen activity from mutating primary command history ([ADR 0102](./0102-buffer-local-alternate-screen-ownership.md)).
2. **Split-only OSC 7 working directory inheritance for default shells:** Only `SplitPane` inherits the source session's validated local OSC 7 directory when spawning a default-shell pane; ordinary `NewTab` retains the configured default directory, while named session profiles retain [ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md) precedence. For default-shell `SplitPane`, explicit `[shell].directory` takes precedence over OSC 7, and all OSC 7 URIs pass through strict host-side local validation (rejecting remote authorities, UNC/device paths, traversal, and non-existent paths without triggering command execution or arbitrary file access) with clean fallback when absent or unusable.
3. **Tab-rail / subtle corner badge for exit status:** Expose latest command running/exit status (`OSC 133;D`) strictly in the tab rail or a subtle corner status badge inside `harbor-app-ui` (hidden when no OSC 133 metadata is present). Do not alter terminal-row `wgpu` rendering or add per-line gutter indicators.
4. **Focus/selection-first command output copy & navigation:** Prompt navigation (`PreviousPrompt` / `NextPrompt`) and `CopyCommandOutput` run as centralized `AppCommand` actions ([ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md)) behind `Confirmation Input Gate` ([ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md)). `CopyCommandOutput` resolves the navigated/selected command first, otherwise the latest command, highlights its output range in the viewport, and copies reflow-safe normalized text to the clipboard.
5. **Client-server IPC protocol v4:** Bump `harbor-ipc` `PROTOCOL_VERSION` from `3` to `4` ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)) to carry prompt navigation, command-output select/copy requests, and latest command exit-status metadata with exact `SessionId` gating and detach/reattach preservation.

## Alternatives Rejected

- **Inheriting OSC 7 on `NewTab` as well as `SplitPane`:** Rejected so `Ctrl+T` continues opening fresh top-level tabs in the user's configured default directory while `SplitPane` preserves local working context.
- **Per-row `wgpu` gutter markers in terminal cells:** Rejected to avoid altering terminal viewport geometry, cell rendering, and GPU layer complexity when a tab-rail/corner badge suffices.

## Consequences

- Shells without OSC 7 or OSC 133 markers keep safe fallback behavior without misleading UI chrome or errors.
- Coordinating `harbor-ipc` `PROTOCOL_VERSION` `3 -> 4` across `harbor-server` and `harbor` preserves full shell-workflow state across GUI detach/reattach.
