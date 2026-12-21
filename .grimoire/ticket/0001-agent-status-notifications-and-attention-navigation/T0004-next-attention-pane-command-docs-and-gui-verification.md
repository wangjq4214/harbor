# Next-Attention-Pane Command, Documentation, and Verification

**Ticket ID:** T0004
**Source:** [Spec 0068](../../spec/0068-agent-status-notifications-and-attention-navigation.md), [ADR 0127](../../adr/0127-agent-progress-status-notifications-and-attention-navigation.md), GitHub Issue #264
**Status:** Done

## Goal

Implement the `app.next-attention-pane` command (`Ctrl+Shift+A` default shortcut) cycling pending-attention panes in tab-rail + pane order with collapsed tab-group auto-expansion and focus-clear, update user documentation for all new protocols and the shortcut, record interactive Windows GUI verification evidence, and pass all Issue #264 quality gates.

## Affected Surfaces

- `crates/harbor-app/src/command.rs` (register `app.next-attention-pane` with default `Ctrl+Shift+A` per [ADR 0040](../../adr/0040-application-command-dispatch-and-keybinding-precedence.md))
- `crates/harbor-app/src/` workspace/palette dispatch and `src/` client command forwarding over IPC v12
- `docs/` (protocol docs for OSC 9;4, OSC 9/777, OSC 7501, notification routing/rate limits, taskbar progress, and `app.next-attention-pane` / `Ctrl+Shift+A` shortcut)
- Verification evidence and quality gate runs per Issue #264

## Approach

- Add `app.next-attention-pane` to `command_registry()` with default shortcut `Ctrl+Shift+A` (unused in current `crates/harbor-app/src/command.rs`), exposed in Command Palette and configurable via `[keybindings.*]`.
- Route invocation to `harbor-server` (or local coordinator) to select the next pending-attention pane in tab-rail + pane order, auto-expand any collapsed `Tab Group` containing the target tab ([ADR 0123](../../adr/0123-vertical-tab-groups-directory-inheritance-and-persistence.md)), activate/focus that pane, and clear its pending attention mark.
- Update relevant user documentation in `docs/` (including bilingual doc rules if applicable under [ADR 0120](../../adr/0120-bilingual-external-documentation-architecture.md)).
- Record interactive Windows GUI verification evidence covering `OSC 9;4` (`tab_rail` + taskbar), `OSC 9`/`777` (`NotificationCard` vs tray `NIF_INFO` + click-to-focus), `OSC 7501` precedence and `OSC 133` fallback, and `Ctrl+Shift+A` cycling including collapsed tab groups.
- Run all Issue #264 quality gates.

## Dependencies and Coordination

- **Blocked by:** `T0002` (requires IPC v12 `NextAttentionPane` and attention-mark clearing).
- **Blocks:** None.
- **Coordination risks:** Shares `crates/harbor-app/` and `src/` with `T0003`; run final interactive Windows GUI verification and full Issue #264 quality gates after `T0003` lands.

## Acceptance

- [x] `app.next-attention-pane` is registered with default shortcut `Ctrl+Shift+A`, appears in the Command Palette, and respects `[keybindings.*]` overrides.
- [x] Invoking `app.next-attention-pane` cycles pending-attention panes in tab-rail + pane order, auto-expands collapsed tab groups containing the target tab, focuses the pane, and clears its attention mark.
- [x] Unit tests cover cycling order, wrap-around, empty attention set (no-op), collapsed-group expansion, and focus-clear.
- [x] User documentation in `docs/` documents OSC 9;4, OSC 9/777 (including coexistence with `777;harbor;`), OSC 7501, notification routing/rate limits, taskbar progress, and `app.next-attention-pane` (`Ctrl+Shift+A`).
- [ ] Interactive Windows GUI verification evidence is recorded covering progress, notifications, badges, tray click-to-focus, and `Ctrl+Shift+A` (automated evidence recorded in `docs/verification/0264-agent-status-protocols-and-attention-navigation.md`; manual desktop clicks on tray balloon/taskbar still need human desktop confirmation).
- [x] All Issue #264 quality gates pass: `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, `python scripts/docs/check_docs.py` (invoked by `check_quick.ps1`), and `pwsh -NoProfile -File scripts/dev/check_quick.ps1`.

## Out of Scope

- Bundled proprietary AI chatbot UI inside the terminal.
