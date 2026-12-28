# UI-Thread-Local Widget Callbacks

**Status:** Active
**Date:** 2026-10-23
**Applies to:** `crates/harbor-widget/src/widgets/button.rs`, `crates/harbor-widget/src/widgets/icon_button.rs`, `crates/harbor-widget/src/widgets/mouse_region.rs`, `crates/harbor-widget/src/widgets/notification_card.rs`
**Enforced by:** `crates/harbor-widget/tests/local_control_callbacks.rs`
**Revisit when:** Widget callbacks need cross-thread invocation instead of UI-thread execution.

## Context

The historical UI/API review F3 identified a mismatch between UI-thread Signal ownership (`Rc<RefCell<_>>`) and Button, IconButton and MouseRegion callback bounds (`Send + Sync`). InteractiveRegion and text-input callbacks already accepted local captures; source inspection also found the same unnecessary restriction on IconButton's `foreground_with` and NotificationCard's dismissal callback.

Removing `Send + Sync` eliminates an artificial threading constraint without moving business effects into widgets.

## Decision

1. **Ordinary UI callbacks are local.** Use `Fn(...) + 'static` without `Send + Sync`, with `Rc` for shared callback storage. The selected affected interfaces are Button/IconButton `on_click`, MouseRegion `on_enter`/`on_exit`, IconButton `foreground_with`, and Notification dismissal. Existing local InteractiveRegion/text-input callbacks remain local. Parameter types and callback timing are preserved.
2. **Do not extrapolate locality across real thread boundaries.** External rendering, scheduling, host and background-work interfaces retain their established ownership and threading contracts. This is not a global `Arc`-to-`Rc` conversion.
3. **Local UI state and business intent remain distinct.** Local callbacks may capture Signal or other UI-local state directly. Application commands still use Dispatcher and Host-owned event-turn reduction/effects. Removing callback bounds does not authorize replacing business intent transport with direct reducer/platform calls.
4. **Preserve routing and lifetime semantics.** Reuse the existing InteractiveRegion state machine, nested-control first refusal, capture/release, disabled checks and keyboard activation timing. Closure replacement and teardown continue following the established reconciliation and HMR lifecycle; local storage must not extend stale callback lifetimes.

## Consequences

- A button can update local reactive state without a command inbox solely to satisfy a thread bound.
- Application call-site simplification can remove demonstrated threading workarounds, but must preserve genuine cross-thread/shared-host coordination, business command ordering, focus and visible behavior.
- `Fn` and `'static` remain deliberate constraints. This decision does not grant implicit clone, borrowed non-static captures, `FnMut`, or runtime cross-thread access to Signal.
- Store/Dispatcher ownership, FIFO delivery, Host reduction and explicit wakeup policies remain applicable. Only the callback-bound rationale is revised.
