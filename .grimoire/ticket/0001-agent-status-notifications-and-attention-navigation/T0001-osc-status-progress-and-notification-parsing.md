# OSC 9;4, OSC 9/777, and OSC 7501 Parsing and Terminal State

**Ticket ID:** T0001
**Source:** [Spec 0068](../../spec/0068-agent-status-notifications-and-attention-navigation.md), [ADR 0127](../../adr/0127-agent-progress-status-notifications-and-attention-navigation.md), GitHub Issue #264
**Status:** Done

## Goal

Add GPU-independent, bounded parsing and session-state tracking for `OSC 9;4` progress, `OSC 9` / `OSC 777;notify` notifications (preserving existing `OSC 777;harbor;` project events), and strict-allowlist `OSC 7501` program status inside `harbor-terminal`, with clean reset on `RIS` and session exit.

## Affected Surfaces

- `crates/harbor-terminal/src/parser/osc.rs` (routing and coexistence with `OSC 777;harbor;`)
- `crates/harbor-terminal/src/parser/` (new bounded parsers for progress/notification/program status)
- `crates/harbor-terminal/src/parser/handlers.rs` (dispatch into state and typed `TerminalOutputEvent`s)
- `crates/harbor-terminal/src/types.rs` and terminal state/reset (`RIS`/session exit)
- Parser and terminal-state unit tests in `crates/harbor-terminal/`

## Approach

- **`OSC 9;4`:** Parse states `0` (hidden/remove), `1` (normal), `2` (error), `3` (indeterminate), and `4` (paused) with optional `0..=100` percentage; reject/consume-ignore malformed values and out-of-range states/percentages.
- **`OSC 9` / `OSC 777;notify`:** Disambiguate `OSC 9;4;...` from `OSC 9;<message>`. Route `OSC 777;notify;<title>;<body>` separately while leaving `OSC 777;harbor;...` (`ProjectEvent`) unchanged. Validate UTF-8, length bounds, and absence of control characters; consume-ignore invalid payloads without truncation.
- **`OSC 7501`:** Parse strict allowlist `OSC 7501;<state>[;<message>]` where `<state>` is `running` | `waiting_input` | `idle` | `error`; consume-ignore unknown states, malformed payloads, oversized strings, or control characters.
- Emit typed output events and retain per-session progress/program status without touching GPU rendering or performing OS I/O ([ADR 0045](../../adr/0045-gpu-independent-terminal-core-boundary.md)). Clear retained progress and `OSC 7501` state on `RIS` and session exit so `OSC 133` fallback works cleanly downstream.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** `T0002` (IPC v12 and server-owned attention/rate-limit/tray host depend on these typed events and state).
- **Coordination risks:** Preserve `OSC 777;harbor;...` (`ProjectEvent`) and `OSC 133` (`ShellIntegrationMarker`) semantics unchanged.

## Acceptance

- [x] `OSC 9;4` states `0..=4` and optional `0..=100` percentages parse into typed progress state/events; malformed/out-of-range inputs are consume-ignored.
- [x] `OSC 9;<message>` (excluding `9;4;...`) and `OSC 777;notify;<title>;<body>` emit bounded typed notification events while `OSC 777;harbor;...` continues routing to `ProjectEvent`.
- [x] `OSC 7501;<state>[;<message>]` accepts only `running`, `waiting_input`, `idle`, and `error`; unknown, oversized, or control-character payloads are consume-ignored.
- [x] `RIS` clears retained `OSC 9;4` progress and `OSC 7501` program status without erasing `OSC 133` fallback contract expectations.
- [x] Parser and terminal-state unit tests cover valid cases, edge cases, coexistence, malformed inputs, and `RIS` reset, and pass under `cargo test -p harbor-terminal`.

## Out of Scope

- IPC protocol changes, server rate limiting, tray notifications, taskbar progress, or UI rendering.
- Arbitrary or key/value `OSC 7501` extensions.
