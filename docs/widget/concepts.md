# Mental models: descriptions, identity and work

English | [Chinese (zh-CN)](../zh-CN/widget/concepts.md)

[WIDGET home](README.md) · Prev: [Learn WIDGET](learn.md) · Next: [Widget catalog](catalog.md)

Think in three separate lifetimes: **a description is rebuilt, a fiber is retained, and a host presents frames**. Conflating them leads to reset editors, stale subscriptions and windows that never wake.

## Translate ideas, not APIs

| Familiar idea | Harbor's model | Do not infer |
| --- | --- | --- |
| React render / Flutter widget build | `Component::build(&self, &mut BuildCx) -> View` describes UI | A DOM, Flutter engine, CSS or Material compatibility |
| Component identity / element identity | Retained fiber matched by compatible type and sibling-local key/position | State migration across parents or global keys |
| React hook state | Ordered `BuildCx::use_state` slots holding `Signal<T>` | React setter queues, render snapshots, automatic batching semantics |
| Flutter editing controller | `TextEditingController` owns coherent single-line editing state | Multiline, password or rich-text editing |
| React portal / Flutter overlay | `Portal` paints children in the root overlay while preserving logical ancestry | A modal dialog service, native window or automatic focus trap |
| Effects after render | Host executes `RuntimeEffects`; external leaves have explicit callbacks | `useEffect`, dependency arrays or generic lifecycle hooks |

The analogies help organize reasoning; they do not specify Harbor behavior.

## Identity determines local lifetime

A `View` is a short-lived description. A fiber retains hooks, subscriptions, children and dirty flags. A generational `FiberId` distinguishes a retained node from a later node reusing its arena slot; application code should normally use `FocusHandle`, not cache internal IDs as durable identity.

Reconciliation rules are parent-local:

1. A key unique in both old and new sibling lists may reuse a compatible type across sibling positions.
2. An unkeyed child reuses a compatible unkeyed child only at the same position.
3. Type/key mismatch mounts fresh state. Duplicate sibling keys produce diagnostics and do not reuse ambiguous identities.
4. Unmatched old fibers unmount and clean up subscriptions/input references.

Use `ComponentExt::keyed`, or `Component::key()` when implementing a component's identity directly. Reordering is supported; moving a keyed child to another parent is not a state-preservation contract. `Runtime::set_root` replaces and tears down the old root even when the new description looks similar.

**Construction matters:** passing a component to `.child(...)`/`view!` (root or child position) defers its build to its own fiber; an already-built `View` passes through unchanged at any position. Calling a child's `.build(cx)` eagerly shares the caller's build context. That can be intentional inside a composite implementation, but is not an independent hook boundary. `BuildCx::stub()` is for prebuilding descriptions; it is not a mounted runtime with persistent subscriptions.

## Signals are pull-based shared cells, not render snapshots

`Signal<T>` is a UI-thread `Rc<RefCell<_>>` handle. Clones refer to the same value. `read()` borrows the **current** value; it does not by itself subscribe the current component. Use `cx.track(&signal)` for an externally owned signal, `store.watch(cx)` for published application state, or `cx.use_state(...)` for a hook-created signal (which subscribes its fiber).

`set(value)` replaces immediately, increments the version and marks subscribed fibers dirty. Ordinary signals do this even for equal values. `Signal::new_distinct` suppresses equal replacements when `T: PartialEq`. Several writes before an update may coalesce dirty work; the next build pulls the latest value, not every intermediate value. This is not React snapshot or queued-updater semantics.

Release a `read()` guard before writing the same signal. A long-lived borrow across a callback or write can panic. A closure that captures a signal handle sees its latest value when it reads; a closure that captures a copied scalar has only that scalar. Be explicit about which behavior you need.

Signals are not a worker-thread messaging mechanism. Use a host channel/action dispatcher and a separate host wake for background intent; mutate UI state on the UI thread.

## Hooks and lifecycle: the exact public seams

The public state hook is `BuildCx::use_state<T: Clone + 'static>(init: impl FnOnce() -> T) -> Signal<T>`. The initializer runs when a new slot is created. Slots are retained by call order, so keep hook calls unconditional and type-stable. `BuildCx::track<T: 'static>(&Signal<T>)` tracks an external dependency; `theme()` reads the inherited theme. There is no public `use_effect`, `use_memo`, `use_ref`, `on_mount` or general component `dispose` hook.

Do not confuse these existing callbacks with a general hook system:

| Public seam | When/why to use it |
| --- | --- |
| `ExternalSurface::on_unmount(Arc<ExternalUnmountFn>)`, where `ExternalUnmountFn = dyn Fn()` | Teardown of a retained external-paint leaf when it leaves the mounted tree |
| `ExternalSurface::on_draw`, `schedule_with`, `ime_with`, `on_input` | External renderer, demand/deadline, focused IME and in-tree input adapters; not component mount effects |
| `BuildCx::register_external_draw`, `register_external_schedule`, `register_external_ime` | Per-build external registrations; ordinarily supplied through `ExternalSurface` builders |
| `LayoutObserver::new(callback)` | Observe committed layout geometry; not a safe substitute for executing business work during build |
| `WindowPlatformHooks::configure_attributes`, `window_created`, `surface_ready` | Native host construction setup with host-lifetime retained setup state, not hooks on every component |

Keep long-lived resources with an explicit owner. Root replacement tears down component-local state; retain any state that must survive outside that root, and clean up external registrations and callbacks.

## Input consumption is a return value, not an effect

Routed input follows capture → target → bubble. A handler returning `EventHandled::Handled` stops the remaining walk after it returns; `Ignored` continues it. `PrimitiveLeaf::handle_event` and `ExternalSurface::on_input` use the same contract. Already executed capture handlers are not undone. Ordinary enclosing activation controls let descendants handle input first; intentional capture interception, such as a scrollbar owning its overlay track, remains possible.

`EventCtx` accumulates focus, pointer capture/release, clipboard, paint and external-input requests. These commit even when the event is consumed, and an Ignored handler may still request effects. Handled does not automatically request repaint; `invalidate_paint()` does not automatically consume input. The public `stop_propagation()` method has been removed: migrate input handlers to returning Handled, not to a replacement context flag.

Hover Enter/Leave and focus-transition notifications are separate deliveries. Consuming one cannot cancel other recipients' required notifications or the ordinary Move that follows hover bookkeeping. Hover repaint also cannot skip the Move's own command submission. An event's consumption does not automatically consume later Up/Cancel/KeyUp/IME events; explicit pointer, shortcut and composition ownership still governs those sequences.

`on_click`/`on_activate` report activation and `on_enter`/`on_exit` observe boundary changes; their void callbacks do not decide propagation. The owning input handler makes that decision. See the compiled consuming/pass-through examples on `ExternalSurface::on_input`'s `ExternalInputFn` and the mounted regressions in `tests/event_consumption.rs`.

## Actions are intent, not state

`Store<S, A>` combines a state signal and a FIFO action inbox. `Dispatcher<A>` is cloneable and write-only; it can cross threads when its action type permits. It does not own a reducer or effect executor. The host/application drains actions at a safe event-turn boundary, decides what they mean, executes business effects and publishes state with `set_state`.

`ShortcutMap<A>` maps key chords to typed actions; `ActionHandler<A>` supplies a compatible ancestor handler. `ActionOutcome::Consumed` stops the triggering keyboard event, while `PassThrough` declines and allows routing to continue. These synchronous routing mechanisms are not the Store's FIFO queue. A handler can enqueue Store intent, but the host must still drain it.

In particular, **enqueuing does not automatically wake the runtime**. For background producers, sending an action and waking the native event loop are separate responsibilities. Even on a UI turn, arrange reduction/publication and runtime invalidation rather than assuming dispatch changes the screen.

See the runnable [counter example](learn.md).

## Invalidation, effects and presentation are different steps

```text
input / background result
    → queue intent → application drains/reduces → publish state
    → mark runtime work → update/reconcile/layout/paint
    → RuntimeEffects + retained scene → host renders/presents
```

Build/layout/paint/hit-test dirty flags distinguish work categories. They are not a guarantee of isolated component execution: dirty build work currently can rebuild from the root. Layout-only invalidation is distinct from rebuilding components. Do not put business side effects in build based on an assumed number of builds.

`RuntimeEffects` describes redraw, waiting/deadlines, cursor, IME and clipboard requests. Core code does not execute native platform effects. `WinitWindowHost` applies them and manages surface outcomes; a custom host must implement the same responsibilities. Tagged editor clipboard requests complete via `Runtime::complete_clipboard`, not ordinary event dispatch.

A quiet host should wait, not continuously poll to hide missing wake/invalidation wiring. A paint request is not a presented frame. See [host recipes](recipes.md) and [testing](testing.md).
