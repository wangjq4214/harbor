# Command Palette Source-Aware Availability, Focus, and Disabled Items

**Status:** Accepted
**Date:** 2026-10-18
**Related:** [ADR 0040](./0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0064](./0064-widget-and-application-component-ownership.md).

## Context

Shortcuts allow context-sensitive commands (such as `terminal.copy-or-interrupt` without selection or primary scrolling in alt-screen) to pass through to the PTY, whereas selecting an unavailable command in the command palette must never leak navigation/Enter input to the PTY. Execution must also honor each command's resulting focus destination.

## Decision

1. **Reuse application command infrastructure and widget text input:** Keep the palette application-owned, sharing `AppCommand` registry, availability, and Host-owned dispatcher execution alongside `harbor-widget` text editing rather than building a second command or editor system.
2. **Source-aware availability without PTY leakage or reason text:** Share availability state between shortcuts and palette, while keeping shortcut `PassThrough` unchanged (`terminal.copy-or-interrupt` stays palette-hidden). Unavailable palette-visible commands render visibly disabled without displaying reason text or hover tooltips, are revalidated before execution, and never forward palette navigation/Enter input to the PTY.
3. **Result-aware focus restoration:** Cancelling/closing the palette restores terminal focus and eligible IME behavior. Executing an action routes focus to that action's destination (e.g., search field, activated tab's terminal, or confirmation overlay) rather than unconditionally refocusing the prior terminal.
4. **Isolate IME composition:** Palette query editing and IME candidate confirmation/cancellation remain isolated from terminal input and must not trigger action execution on IME commit.

## Consequences

- Command availability and shortcut `PassThrough` stay cleanly decoupled without leaking palette keystrokes to the PTY.
