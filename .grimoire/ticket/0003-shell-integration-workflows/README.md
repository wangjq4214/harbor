# Shell-Integration Workflows

**Source:** [Spec 0059](../../spec/0059-shell-integration-workflows.md), GitHub Issue #160 (parent #151), [ADR 0119](../../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0106](../../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md)
**Ticket folder:** `.grimoire/ticket/0003-shell-integration-workflows/`

## Overview

Deliver Harbor's `#160` (`[N09]`) shell-integration workflows on top of existing OSC 7 and OSC 133 parsing: bounded primary-buffer `ContentAnchor` command tracking (`A`/`B`/`C`/`D`), prompt boundary navigation, focus/selection-first single-command output highlight & copy, tab-rail/subtle-corner exit-status badge (without modifying terminal-row `wgpu` rendering), and split-only OSC 7 local directory inheritance for default shells coordinated across `harbor-ipc` `PROTOCOL_VERSION` 4.

## Delivery Surfaces

- **Primary command-anchor tracker, navigation & output extraction:** `crates/harbor-terminal/src/` (command tracker, `screen/`, `lib.rs`, `types.rs`, `read_model.rs`) under `--no-default-features`
- **Server split-pane OSC 7 policy & IPC v4 synchronization:** `crates/harbor-ipc/src/` (`lib.rs`, `protocol.rs`, `codec.rs`), `crates/harbor-server/src/` (`workspace.rs`, `runtime.rs`), `src/profile_launch.rs` (shared/reused validation)
- **Application commands, keybindings, palette & exit-status badge UI:** `crates/harbor-app/src/` (`command.rs`, `keybindings.rs`, `tab_manager.rs`, `terminal_view.rs`), `crates/harbor-app-ui/src/` (`tab_rail.rs`, `workspace.rs`, `palette.rs`), `src/ipc_client.rs`, `src/remote_session/`
- **Windows runtime evidence & documentation:** `docs/verification/0160-shell-integration-workflows.md`, `docs/terminal/vt.md`, `docs/app/commands.md`, `docs/app/panes.md`, `docs/developer/roadmap.md`, `docs/developer/progress.md`

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| `T0001` | `T0002` | `harbor-server` and `harbor-ipc` v4 expose prompt-navigation, command-output selection/copy, and latest command status from `harbor-terminal`'s command tracker |
| `T0002` | `T0003` | `harbor-app` and `harbor-app-ui` dispatch `AppCommand` actions and render exit-status metadata synced over `harbor-ipc` v4 |
| `T0003` | `T0004` | End-to-end Windows ConPTY verification requires complete wired commands, keybindings/palette, split inheritance, and exit-status UI |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| `T0001`, `T0002` | Shared `CommandStatus` / action contract between `harbor-terminal` and `harbor-ipc` | `T0001` defines stable GPU-free summary/navigation/output-copy types on `Terminal`; `T0002` maps them cleanly to IPC v4 DTOs |
| `T0002`, `T0003` | `PROTOCOL_VERSION` 3 → 4 bump across `harbor-server` and `harbor` client | `T0002` completes IPC protocol, codec, and server handlers; `T0003` wires frontend IPC client, `AppCommand`, and `harbor-app-ui` |

## Recommended Order

1. `T0001` (Primary-buffer bounded `ContentAnchor` command tracker, prompt navigation, and command-output highlight/copy in `harbor-terminal`).
2. `T0002` (Split-only OSC 7 local directory inheritance in `harbor-server` + `harbor-ipc` `PROTOCOL_VERSION` 4).
3. `T0003` (`AppCommand` variants, configurable keybindings, Command Palette entries, and `view!`-composed tab/corner exit-status badge).
4. `T0004` (Windows ConPTY runtime verification with OSC 7/133 and fallback shells + documentation updates).

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| `T0001` | [T0001-primary-command-anchor-model-and-navigation.md](./T0001-primary-command-anchor-model-and-navigation.md) | Track bounded primary-buffer OSC 133 command anchors, navigate prompts, and select/extract single-command output across reflow/eviction |
| `T0002` | [T0002-server-osc7-split-inheritance-and-ipc-v4.md](./T0002-server-osc7-split-inheritance-and-ipc-v4.md) | Validate/inherit local OSC 7 CWD on default-shell `SplitPane` and upgrade `harbor-ipc` to `PROTOCOL_VERSION` 4 |
| `T0003` | [T0003-shell-workflow-commands-palette-and-exit-badge.md](./T0003-shell-workflow-commands-palette-and-exit-badge.md) | Wire `PreviousPrompt`/`NextPrompt`/`CopyCommandOutput` commands, keybindings, palette, and hidden-by-default exit-status badge |
| `T0004` | [T0004-windows-shell-integration-evidence-and-docs.md](./T0004-windows-shell-integration-evidence-and-docs.md) | Capture real Windows runtime evidence for OSC 7/133 and `cmd.exe` fallback, and update protocol/app/developer docs |
