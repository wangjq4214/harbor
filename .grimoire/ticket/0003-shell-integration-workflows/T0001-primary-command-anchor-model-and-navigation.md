# Primary Command Anchor Model, Navigation, and Output Extraction

**Ticket ID:** T0001
**Source:** [Spec 0059](../../spec/0059-shell-integration-workflows.md), GitHub Issue #160, [ADR 0119](../../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0042](../../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0045](../../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0102](../../adr/0102-buffer-local-alternate-screen-ownership.md)
**Status:** Open

## Goal

Build a GPU-free, bounded primary-buffer command-anchor model in `harbor-terminal` that tracks OSC 133 (`A`/`B`/`C`/`D`) command lifecycles across resize reflow and scrollback eviction, supports prompt-boundary navigation, and resolves/selects/extracts a single command's output text.

## Affected Surfaces

- `crates/harbor-terminal/src/` (new command-tracker module, `screen.rs` / `screen/anchors.rs`, `lib.rs`, `types.rs`)
- `crates/harbor-terminal` unit and integration tests (`--no-default-features`)

## Approach

- Track `CommandRecord` entries strictly on the Primary buffer (capped at `256` records, oldest-first eviction), recording `ContentAnchor` bounds for prompt (`A`–`B`), input (`B`–`C`), and output (`C`–`D`), plus lifecycle state (`Prompting`, `Running`, `Finished(Option<i32>)`).
- Ignore or isolate alternate-screen buffer activity per [ADR 0102](../../adr/0102-buffer-local-alternate-screen-ownership.md) so full-screen TUI applications never corrupt primary command history.
- Hook `ContentAnchor` updates on primary reflow, invalidate/drop records whose anchor lines are evicted by history capacity or `CSI 3 J` / `RIS` (`ESC c`), and reset active navigation focus cleanly when invalidated.
- Expose `Terminal` methods for:
  - `previous_prompt()` / `next_prompt()`: advance/rewind navigated command focus and scroll the viewport safely (no-op when OSC 133 history is absent).
  - `select_and_extract_command_output()`: resolve the target command in priority order (navigated command or command intersecting active selection/cursor, else latest command), apply the viewport selection highlight over its output anchors, and extract reflow-normalized text (handling soft wraps without artificial newlines; graceful `None` on empty/evicted/absent output).
  - `latest_command_status()`: expose `Option<CommandStatus>` (`None` when no OSC 133 markers have been observed on the session).

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** `T0002`, `T0003`, `T0004`.
- **Coordination risks:** Defines the `CommandStatus` / command-workflow API on `harbor_terminal::Terminal` consumed by `harbor-ipc` and `harbor-server` in `T0002`.

## Acceptance

- [ ] Primary buffer records up to `256` OSC 133 command entries (`A`/`B`/`C`/`D;exit`) with oldest-first eviction and clean reset on `RIS`.
- [ ] Alternate-screen sequences do not create, mutate, or clear primary command history.
- [ ] Width resize/reflow preserves command prompt and output `ContentAnchor` projections; scrollback eviction invalidates evicted entries without panics or corrupt ranges.
- [ ] `previous_prompt()` / `next_prompt()` scroll deterministically across retained commands and no-op safely when no OSC 133 markers exist.
- [ ] `select_and_extract_command_output()` prefers navigated/selected command over latest command, sets selection over the output range, reconstructs soft-wrapped lines cleanly, and returns `None` safely on evicted/empty/unsupported sessions.
- [ ] All tests pass under `pwsh -NoLogo -NoProfile -File scripts/dev/test_cargo.ps1 --locked -p harbor-terminal --no-default-features`.

## Out of Scope

- IPC serialization, `harbor-server` `SplitPane` OSC 7 inheritance, `AppCommand`/keybindings, and UI badges (`T0002`–`T0003`).
- Modifying `wgpu` terminal-row rendering.
