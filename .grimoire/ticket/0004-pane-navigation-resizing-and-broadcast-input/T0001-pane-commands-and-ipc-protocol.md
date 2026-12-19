# Pane Commands and IPC Protocol v9

**Ticket ID:** T0001
**Source:** [Spec 0065](../../spec/0065-pane-navigation-resizing-and-broadcast-input.md) (`R1`, `R2`, `R3`, `R4`)
**Status:** Todo

## Goal

Register the nine new palette-visible pane commands and default bindings in `harbor-app`, and extend `harbor-ipc` (`PROTOCOL_VERSION = 9`) with the DTO actions and tab broadcast state needed by navigation, resizing, and broadcast input.

## Affected Surfaces

- `crates/harbor-app/src/command.rs`: `PaneCommand` variants, `build_command_registry` descriptors, default chords (`Alt+Left/Right/Up/Down`, `Alt+Shift+Left/Right/Up/Down`, `None` for `app.toggle-broadcast-input`), and Command Palette availability predicates.
- `crates/harbor-app/src/tab_view.rs` (and `crates/harbor-app/src/workspace/`): project `broadcast_input: bool` onto `TabSnapshot` / `TabUiState` so palette availability and UI chrome can read active-tab broadcast state.
- `crates/harbor-ipc/src/lib.rs`, `protocol.rs`, `codec.rs`: bump `PROTOCOL_VERSION` from `8` to `9`, extend `PaneActionDto` (directional focus, directional resize, split ratio sync, toggle broadcast input), and add `broadcast_input: bool` to `TabSummaryDto`.
- `crates/harbor-server/src/workspace/topology.rs` & `src/remote_session/`: initial exhaustiveness/plumbing for new DTO variants and `TabSummaryDto::broadcast_input` projection.

## Approach

- Add nine `PaneCommand` entries matching existing `app.*` naming:
  - `app.focus-pane-left`, `app.focus-pane-right`, `app.focus-pane-up`, `app.focus-pane-down` (`Alt+Left/Right/Up/Down`).
  - `app.resize-pane-left`, `app.resize-pane-right`, `app.resize-pane-up`, `app.resize-pane-down` (`Alt+Shift+Left/Right/Up/Down`).
  - `app.toggle-broadcast-input` (`default_chords: Vec::new()`).
- Ensure all nine participate in `[keybindings.*]` TOML override resolution (`resolve_keybindings` / `validate_keybindings`, [ADR 0040](../../adr/0040-application-command-dispatch-and-keybinding-precedence.md)) and report unavailable in Command Palette when the active tab is single-pane or maximized ([ADR 0069](../../adr/0069-command-palette-source-aware-availability-and-focus.md)).
- Include a deterministic split-node path/identifier in the IPC split-ratio sync variant so frontend mouse drags can address any nested split in `PaneNodeDto`.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0002, T0003.
- **Coordination risks:** Touching `PaneCommand`, `PaneActionDto`, and `TabSummaryDto` affects `harbor-server`, `harbor-app`, and `src/remote_session`; keep initial match arms compiling cleanly before T0002 and T0003 diverge.

## Acceptance

- [ ] `harbor-app` unit tests verify unique IDs, default bindings (`Alt+Arrow`, `Alt+Shift+Arrow`, unbound `app.toggle-broadcast-input`), `[keybindings.*]` TOML overrides, and Command Palette availability when single-pane or maximized.
- [ ] `harbor-ipc` tests verify `PROTOCOL_VERSION == 9` and codec round-trip for all new `PaneActionDto` variants and `TabSummaryDto::broadcast_input`.
- [ ] Existing `crates/harbor-ipc`, `crates/harbor-app`, and `crates/harbor-server` tests compile and pass with updated DTOs.

## Out of Scope

- Spatial geometry focus calculation and divider ratio mutation logic (T0002).
- Server broadcast routing fan-out and warning chrome UI (T0003).
