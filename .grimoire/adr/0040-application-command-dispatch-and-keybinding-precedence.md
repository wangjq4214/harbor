# Application Command Dispatch and Keybinding Precedence

**Status:** Active
**Date:** 2026-09-18
**Applies to:** `crates/harbor-app/src/command.rs`, `crates/harbor-app/src/command/keybindings.rs`, `crates/harbor-config/src/`
**Enforced by:** `crates/harbor-app/src/command.rs`, `crates/harbor-config/src/tests.rs`
**Revisit when:** Keybinding dispatch adopts a generic pub/sub bus or stops returning synchronous Consumed/PassThrough outcomes.

## Context

Harbor needs configurable keybindings and shared command invocation across shortcuts, buttons, menus, and the command palette without letting UI-only chords leak to the PTY. A generic pub/sub message bus would attract internal PTY/redraw/lifecycle events that are not user-invokable commands, whereas stringly typed commands would weaken internal exhaustiveness.

## Decision

- Maintain a typed internal `AppCommand` layer exclusively for user-invokable application operations, mapped to stable string command IDs at configuration and palette boundaries. Do not introduce a generic pub/sub bus or model internal notifications as application commands.
- Route shortcuts, buttons, menus, and the command palette through one application command dispatcher backed by the scoped FIFO event-turn transport.
- A matched keybinding returns `Consumed` or `PassThrough` synchronously: `Consumed` enqueues the command and stops keyboard delivery; `PassThrough` forwards the same event to the focused terminal without enqueueing. This preserves `terminal.copy-or-interrupt` on `Ctrl+C` (copy if selection exists, else pass interrupt to PTY), distinct from `terminal.copy` (`Ctrl+Shift+C`, always copies).
- Structured `[keybindings.*]` TOML tables ([`harbor-config`](../../crates/harbor-config/src/lib.rs)) reject duplicate chord ownership and invalid overrides atomically as a complete override set while retaining other valid startup settings.

## Consequences

- UI-only consumed chords cannot leak bytes to the PTY, while context-sensitive bindings can deliberately pass through.
- Shortcut and palette invocation share command identity, availability, and Host-owned execution.
