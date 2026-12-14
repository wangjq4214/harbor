# Return-Driven Event Consumption and Unconditional Commit

**Status:** Accepted
**Date:** 2026-10-25

## Context

Previously, `harbor-widget` discarded handler `EventHandled` return values and checked only `EventCtx::stop_propagation()`, causing extension handlers returning `EventHandled::Handled` to fail to stop enclosing controls, while a hover-redraw short circuit could skip committing a `Move` event's accumulated commands.

## Decision

1. **Return-driven propagation only:** `EventHandled::Handled` stops further routing of the current event walk after the handler finishes; `Ignored` continues propagation (without implying no side effects occurred). Apply uniformly to built-in widgets and `ExternalSurface` / `PrimitiveLeaf` handlers.
2. **Remove public `EventCtx::stop_propagation()`:** Keep `EventCtx` for deferred side-effect requests (focus, pointer capture/release, invalidation, clipboard) with no second mutable stop flag.
3. **Separate observation/activation from routing consumption:** Callbacks like `on_click` and `on_enter`/`on_exit` remain distinct from input-routing handlers returning `EventHandled`.
4. **Consumption is local and never rolls back commands:** Stopping propagation does not undo already-executed capture handlers, suppress separately delivered hover/focus notifications, or automatically consume later `Up`/`Cancel`/IME events. Accumulated `EventCtx` commands always commit unconditionally after routing, even when stopped or when hover triggers a redraw.

## Alternatives Rejected

- Browser-style separate default-action cancellation or a Flutter-style gesture arena.

## Consequences

- One unambiguous consumption protocol governs built-in and extension handlers without silent command drops on redraw or consumption.
