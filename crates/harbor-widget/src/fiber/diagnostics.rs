use super::{FiberId, ReconcileDiagnostic};
use crate::layout::LayoutDiagnostic;
use std::cell::RefCell;

type DiagnosticHook = Box<dyn FnMut(&FiberDiagnostic)>;

thread_local! {
    static DIAGNOSTIC_HOOK: RefCell<Option<DiagnosticHook>> = const { RefCell::new(None) };
}

/// Structured runtime diagnostic surfaced during debug/dev builds.
#[derive(Clone, Debug, PartialEq)]
pub enum FiberDiagnostic {
    /// A sibling key occurred more than once in one reconciliation list.
    DuplicateSiblingKey {
        /// The underlying reconciliation diagnostic.
        diagnostic: ReconcileDiagnostic,
        /// Rust type name of the parent view, or `"<unknown>"` when absent.
        parent_widget: &'static str,
    },
    /// A flex wrapper (`Expanded`/`Flexible`) was placed outside a valid flex parent.
    InvalidFlexUsage {
        /// The fiber that recorded the diagnostic.
        fiber: FiberId,
        /// Rust type name of the fiber's view, or `"<unknown>"` when absent.
        widget: &'static str,
        /// Whether `fiber` is the tree root.
        is_root: bool,
        /// The underlying layout diagnostic (`InvalidFlexParent` or `ConflictingFlexParentData`).
        diagnostic: LayoutDiagnostic,
    },
}

struct DiagnosticHookGuard {
    previous: Option<DiagnosticHook>,
}

impl Drop for DiagnosticHookGuard {
    fn drop(&mut self) {
        DIAGNOSTIC_HOOK.with(|slot| {
            // Avoid double-panicking if the caller panicked while a hook was borrowed.
            if let Ok(mut guard) = slot.try_borrow_mut() {
                *guard = self.previous.take();
            }
        });
    }
}

/// Installs a thread-local hook for the duration of `f` to observe surfaced
/// [`FiberDiagnostic`] events in debug/dev builds, restoring the previous hook
/// on both normal return and unwind.
pub fn with_diagnostic_hook<R>(
    hook: impl FnMut(&FiberDiagnostic) + 'static,
    f: impl FnOnce() -> R,
) -> R {
    let previous = DIAGNOSTIC_HOOK.with(|slot| slot.borrow_mut().replace(Box::new(hook)));
    let _guard = DiagnosticHookGuard { previous };
    f()
}

/// Runs `f` while collecting all surfaced [`FiberDiagnostic`] events on the
/// current thread.
pub fn collect_diagnostics<R>(f: impl FnOnce() -> R) -> (R, Vec<FiberDiagnostic>) {
    use std::cell::RefCell;
    use std::rc::Rc;

    let collected = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&collected);
    let result = with_diagnostic_hook(
        move |diagnostic| {
            sink.borrow_mut().push(diagnostic.clone());
        },
        f,
    );
    let diagnostics = collected.borrow_mut().drain(..).collect();
    (result, diagnostics)
}

#[cfg(debug_assertions)]
fn emit_to_hook(diagnostic: &FiberDiagnostic) {
    DIAGNOSTIC_HOOK.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut()
            && let Some(hook) = guard.as_mut()
        {
            hook(diagnostic);
        }
    });
}

#[cfg(debug_assertions)]
pub(crate) fn report_reconcile_diagnostic(
    diagnostic: &ReconcileDiagnostic,
    parent_widget: &'static str,
) {
    match diagnostic {
        ReconcileDiagnostic::DuplicateSiblingKey {
            parent,
            list,
            key,
            occurrences,
        } => {
            tracing::warn!(
                target: "harbor_widget::diagnostics",
                parent_fiber = ?parent,
                parent_widget,
                list = ?list,
                key = key.text(),
                occurrences = ?occurrences,
                "duplicate sibling key during reconciliation; refusing to reuse duplicate fibers"
            );
            emit_to_hook(&FiberDiagnostic::DuplicateSiblingKey {
                diagnostic: diagnostic.clone(),
                parent_widget,
            });
        }
    }
}

#[cfg(debug_assertions)]
pub(crate) fn report_layout_diagnostic(
    fiber: FiberId,
    widget: &'static str,
    is_root: bool,
    diagnostic: LayoutDiagnostic,
) {
    match diagnostic {
        LayoutDiagnostic::InvalidFlexParent => {
            tracing::warn!(
                target: "harbor_widget::diagnostics",
                fiber = ?fiber,
                widget,
                is_root,
                diagnostic = ?diagnostic,
                "flex child (Expanded/Flexible) has an invalid parent; falling back to ordinary layout"
            );
        }
        LayoutDiagnostic::ConflictingFlexParentData => {
            tracing::warn!(
                target: "harbor_widget::diagnostics",
                fiber = ?fiber,
                widget,
                is_root,
                diagnostic = ?diagnostic,
                "nested or conflicting flex parent data (Expanded/Flexible inside flex wrapper); falling back to ordinary layout"
            );
        }
        LayoutDiagnostic::UnboundedFlex | LayoutDiagnostic::Overflow { .. } => return,
    }
    emit_to_hook(&FiberDiagnostic::InvalidFlexUsage {
        fiber,
        widget,
        is_root,
        diagnostic,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fiber::reconcile::{
        ReconcileSiblingList, create_fiber_from_view, reconcile_children,
    };
    use crate::fiber::{FiberArena, layout_fiber};
    use crate::layout::{BoxConstraints, Point, Size};
    use crate::runtime::DEFAULT_TEXT_METRICS;
    use crate::view::{AnyView, Key, View};
    use crate::widgets::flex::{Axis, Flex};
    use crate::widgets::flexible::{Expanded, Flexible};
    use crate::widgets::sized_box::SizedBox;
    use std::cell::RefCell;
    use std::fmt;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Level, Metadata, Subscriber};

    struct ParentDummy;
    impl AnyView for ParentDummy {}

    struct ChildDummy;
    impl AnyView for ChildDummy {}

    #[derive(Clone, Debug)]
    struct CapturedEvent {
        level: Level,
        target: String,
        fields: Vec<(String, String)>,
    }

    struct FieldRecorder<'a>(&'a mut Vec<(String, String)>);

    impl Visit for FieldRecorder<'_> {
        fn record_str(&mut self, field: &Field, value: &str) {
            self.0.push((field.name().to_string(), value.to_string()));
        }

        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            self.0
                .push((field.name().to_string(), format!("{value:?}")));
        }
    }

    struct CapturingSubscriber {
        events: Arc<Mutex<Vec<CapturedEvent>>>,
    }

    impl Subscriber for CapturingSubscriber {
        fn enabled(&self, metadata: &Metadata<'_>) -> bool {
            metadata.target() == "harbor_widget::diagnostics"
        }

        fn new_span(&self, _span: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }

        fn record(&self, _span: &Id, _values: &Record<'_>) {}

        fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

        fn event(&self, event: &Event<'_>) {
            if !self.enabled(event.metadata()) {
                return;
            }
            let mut fields = Vec::new();
            event.record(&mut FieldRecorder(&mut fields));
            self.events.lock().unwrap().push(CapturedEvent {
                level: *event.metadata().level(),
                target: event.metadata().target().to_string(),
                fields,
            });
        }

        fn enter(&self, _span: &Id) {}

        fn exit(&self, _span: &Id) {}
    }

    fn capture_events_and_diagnostics<R>(
        f: impl FnOnce() -> R,
    ) -> (R, Vec<FiberDiagnostic>, Vec<CapturedEvent>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let subscriber = CapturingSubscriber {
            events: Arc::clone(&events),
        };
        let (result, diagnostics) =
            tracing::subscriber::with_default(subscriber, || collect_diagnostics(f));
        let captured = events.lock().unwrap().drain(..).collect();
        (result, diagnostics, captured)
    }

    fn keyed_child(key: &str) -> View {
        View::new(ChildDummy, Vec::new(), Some(Key::new(key)))
    }

    fn insert_view(arena: &mut FiberArena, view: impl AnyView, children: Vec<FiberId>) -> FiberId {
        let mut fiber = crate::fiber::Fiber::new(
            view.key().cloned(),
            view.widget_type(),
            Some(std::sync::Arc::new(view)),
        );
        fiber.children = children.clone();
        let id = arena.insert(fiber);
        for child in children {
            if let Some(child_fiber) = arena.get_mut(child) {
                child_fiber.parent = Some(id);
            }
        }
        id
    }

    fn event_field<'a>(event: &'a CapturedEvent, name: &str) -> Option<&'a str> {
        event
            .fields
            .iter()
            .find(|(field, _)| field == name)
            .map(|(_, value)| value.as_str())
    }

    #[test]
    fn duplicate_sibling_keys_surface_for_incoming_and_previous_lists() {
        let ((), diagnostics, events) = capture_events_and_diagnostics(|| {
            let mut arena = FiberArena::new();
            let parent_id = create_fiber_from_view(
                &mut arena,
                None,
                View::new(ParentDummy, vec![keyed_child("a"), keyed_child("b")], None),
            );
            let old_children = arena.get(parent_id).unwrap().children.clone();
            let dup_children = reconcile_children(
                &mut arena,
                parent_id,
                &old_children,
                vec![keyed_child("dup-key"), keyed_child("dup-key")],
            );
            arena.get_mut(parent_id).unwrap().children = dup_children.clone();

            reconcile_children(
                &mut arena,
                parent_id,
                &dup_children,
                vec![keyed_child("clean")],
            );
        });

        #[cfg(debug_assertions)]
        {
            assert_eq!(diagnostics.len(), 2);
            match &diagnostics[0] {
                FiberDiagnostic::DuplicateSiblingKey {
                    diagnostic:
                        ReconcileDiagnostic::DuplicateSiblingKey {
                            list,
                            key,
                            occurrences,
                            ..
                        },
                    parent_widget,
                } => {
                    assert_eq!(*list, ReconcileSiblingList::Incoming);
                    assert_eq!(key, &Key::new("dup-key"));
                    assert_eq!(occurrences, &vec![0, 1]);
                    assert!(parent_widget.contains("ParentDummy"));
                }
                other => panic!("unexpected diagnostic: {other:?}"),
            }
            match &diagnostics[1] {
                FiberDiagnostic::DuplicateSiblingKey {
                    diagnostic:
                        ReconcileDiagnostic::DuplicateSiblingKey {
                            list,
                            key,
                            occurrences,
                            ..
                        },
                    parent_widget,
                } => {
                    assert_eq!(*list, ReconcileSiblingList::Previous);
                    assert_eq!(key, &Key::new("dup-key"));
                    assert_eq!(occurrences, &vec![0, 1]);
                    assert!(parent_widget.contains("ParentDummy"));
                }
                other => panic!("unexpected diagnostic: {other:?}"),
            }

            assert_eq!(events.len(), 2);
            for event in &events {
                assert_eq!(event.level, Level::WARN);
                assert_eq!(event.target, "harbor_widget::diagnostics");
                assert_eq!(event_field(event, "key"), Some("dup-key"));
                assert!(
                    event_field(event, "parent_widget").is_some_and(|w| w.contains("ParentDummy"))
                );
            }
        }
        #[cfg(not(debug_assertions))]
        {
            assert!(diagnostics.is_empty());
            assert!(events.is_empty());
        }
    }

    #[test]
    fn clean_keyed_reconciliation_surfaces_no_diagnostics_or_warnings() {
        let ((), diagnostics, events) = capture_events_and_diagnostics(|| {
            let mut arena = FiberArena::new();
            let parent_id = create_fiber_from_view(
                &mut arena,
                None,
                View::new(ParentDummy, vec![keyed_child("a"), keyed_child("b")], None),
            );
            let old_children = arena.get(parent_id).unwrap().children.clone();
            reconcile_children(
                &mut arena,
                parent_id,
                &old_children,
                vec![keyed_child("b"), keyed_child("a")],
            );
        });

        assert!(diagnostics.is_empty());
        assert!(events.is_empty());
    }

    #[test]
    fn invalid_and_conflicting_flex_usage_surfaces_diagnostics_and_warnings() {
        let constraints = BoxConstraints::loose(Size::new(200.0, 100.0));

        // 1. Root Expanded/Flexible -> InvalidFlexParent (is_root: true)
        for is_expanded in [true, false] {
            let (_, diagnostics, events) = capture_events_and_diagnostics(|| {
                let mut arena = FiberArena::new();
                let leaf = insert_view(
                    &mut arena,
                    SizedBox::new(Size::new(20.0, 10.0)).unwrap(),
                    vec![],
                );
                let root = if is_expanded {
                    insert_view(&mut arena, Expanded::new(), vec![leaf])
                } else {
                    insert_view(&mut arena, Flexible::new(), vec![leaf])
                };
                layout_fiber(
                    &mut arena,
                    root,
                    constraints,
                    Point::ZERO,
                    &DEFAULT_TEXT_METRICS,
                )
            });

            #[cfg(debug_assertions)]
            {
                assert_eq!(diagnostics.len(), 1);
                match &diagnostics[0] {
                    FiberDiagnostic::InvalidFlexUsage {
                        is_root,
                        diagnostic,
                        widget,
                        ..
                    } => {
                        assert!(*is_root);
                        assert_eq!(*diagnostic, LayoutDiagnostic::InvalidFlexParent);
                        let expected = if is_expanded { "Expanded" } else { "Flexible" };
                        assert!(widget.contains(expected), "unexpected widget: {widget}");
                    }
                    other => panic!("unexpected diagnostic: {other:?}"),
                }
                assert_eq!(events.len(), 1);
                assert_eq!(events[0].level, Level::WARN);
                assert_eq!(events[0].target, "harbor_widget::diagnostics");
                assert_eq!(event_field(&events[0], "is_root"), Some("true"));
            }
            #[cfg(not(debug_assertions))]
            {
                assert!(diagnostics.is_empty());
                assert!(events.is_empty());
            }
        }

        // 2. Non-root, non-flex parent with Expanded child -> InvalidFlexParent (is_root: false)
        let (_, diagnostics, events) = capture_events_and_diagnostics(|| {
            let mut arena = FiberArena::new();
            let leaf = insert_view(
                &mut arena,
                SizedBox::new(Size::new(20.0, 10.0)).unwrap(),
                vec![],
            );
            let wrapper = insert_view(&mut arena, Expanded::new(), vec![leaf]);
            let parent = insert_view(&mut arena, ParentDummy, vec![wrapper]);
            let root = insert_view(&mut arena, Flex::new(Axis::Horizontal), vec![parent]);
            layout_fiber(
                &mut arena,
                root,
                constraints,
                Point::ZERO,
                &DEFAULT_TEXT_METRICS,
            )
        });

        #[cfg(debug_assertions)]
        {
            assert_eq!(diagnostics.len(), 1);
            match &diagnostics[0] {
                FiberDiagnostic::InvalidFlexUsage {
                    is_root,
                    diagnostic,
                    widget,
                    ..
                } => {
                    assert!(!*is_root);
                    assert_eq!(*diagnostic, LayoutDiagnostic::InvalidFlexParent);
                    assert!(widget.contains("ParentDummy"));
                }
                other => panic!("unexpected diagnostic: {other:?}"),
            }
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].level, Level::WARN);
            assert_eq!(events[0].target, "harbor_widget::diagnostics");
            assert_eq!(event_field(&events[0], "is_root"), Some("false"));
        }
        #[cfg(not(debug_assertions))]
        {
            assert!(diagnostics.is_empty());
            assert!(events.is_empty());
        }

        // 3. Nested Expanded inside Flexible -> InvalidFlexParent + ConflictingFlexParentData
        let (_, diagnostics, events) = capture_events_and_diagnostics(|| {
            let mut arena = FiberArena::new();
            let leaf = insert_view(
                &mut arena,
                SizedBox::new(Size::new(20.0, 10.0)).unwrap(),
                vec![],
            );
            let inner = insert_view(&mut arena, Expanded::new(), vec![leaf]);
            let outer = insert_view(&mut arena, Flexible::new(), vec![inner]);
            layout_fiber(
                &mut arena,
                outer,
                constraints,
                Point::ZERO,
                &DEFAULT_TEXT_METRICS,
            )
        });

        #[cfg(debug_assertions)]
        {
            assert_eq!(diagnostics.len(), 2);
            assert!(diagnostics.iter().any(|d| matches!(
                d,
                FiberDiagnostic::InvalidFlexUsage {
                    diagnostic: LayoutDiagnostic::ConflictingFlexParentData,
                    ..
                }
            )));
            assert!(diagnostics.iter().any(|d| matches!(
                d,
                FiberDiagnostic::InvalidFlexUsage {
                    diagnostic: LayoutDiagnostic::InvalidFlexParent,
                    ..
                }
            )));
            assert_eq!(events.len(), 2);
            assert!(events.iter().all(|e| e.level == Level::WARN));
        }
        #[cfg(not(debug_assertions))]
        {
            assert!(diagnostics.is_empty());
            assert!(events.is_empty());
        }
    }

    #[test]
    fn valid_flex_containers_surface_no_diagnostics_or_warnings() {
        let constraints = BoxConstraints::tight(Size::new(200.0, 100.0));
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let (outcome, diagnostics, events) = capture_events_and_diagnostics(|| {
                let mut arena = FiberArena::new();
                let leaf = insert_view(
                    &mut arena,
                    SizedBox::new(Size::new(20.0, 10.0)).unwrap(),
                    vec![],
                );
                let expanded = insert_view(&mut arena, Expanded::new(), vec![leaf]);
                let flex = insert_view(&mut arena, Flex::new(axis), vec![expanded]);
                layout_fiber(
                    &mut arena,
                    flex,
                    constraints,
                    Point::ZERO,
                    &DEFAULT_TEXT_METRICS,
                )
            });

            assert!(outcome.committed);
            assert!(diagnostics.is_empty());
            assert!(events.is_empty());
        }
    }

    #[test]
    fn failed_layout_trial_surfaces_no_diagnostics() {
        let invalid = BoxConstraints {
            min: Size::new(f32::NAN, 0.0),
            max: Size::new(100.0, 100.0),
        };
        let (outcome, diagnostics, events) = capture_events_and_diagnostics(|| {
            let mut arena = FiberArena::new();
            let leaf = insert_view(
                &mut arena,
                SizedBox::new(Size::new(20.0, 10.0)).unwrap(),
                vec![],
            );
            let root = insert_view(&mut arena, Expanded::new(), vec![leaf]);
            layout_fiber(
                &mut arena,
                root,
                invalid,
                Point::ZERO,
                &DEFAULT_TEXT_METRICS,
            )
        });

        assert!(!outcome.committed);
        assert!(diagnostics.is_empty());
        assert!(events.is_empty());
    }

    #[test]
    fn with_diagnostic_hook_restores_outer_hook_on_return_and_unwind() {
        let outer_count = Rc::new(RefCell::new(0usize));
        let inner_count = Rc::new(RefCell::new(0usize));
        let outer_sink = Rc::clone(&outer_count);
        let inner_sink = Rc::clone(&inner_count);

        let trigger = || {
            let mut arena = FiberArena::new();
            let parent_id = create_fiber_from_view(
                &mut arena,
                None,
                View::new(ParentDummy, vec![keyed_child("a")], None),
            );
            let old = arena.get(parent_id).unwrap().children.clone();
            reconcile_children(
                &mut arena,
                parent_id,
                &old,
                vec![keyed_child("x"), keyed_child("x")],
            );
        };

        with_diagnostic_hook(
            move |_| {
                *outer_sink.borrow_mut() += 1;
            },
            || {
                let inner_normal = Rc::clone(&inner_count);
                with_diagnostic_hook(
                    move |_| {
                        *inner_normal.borrow_mut() += 1;
                    },
                    trigger,
                );
                // Outer hook must be restored after normal return.
                trigger();

                let panic_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    with_diagnostic_hook(
                        move |_| {
                            *inner_sink.borrow_mut() += 1;
                        },
                        || {
                            trigger();
                            panic!("simulated unwind");
                        },
                    );
                }));
                assert!(panic_result.is_err());
                // Outer hook must be restored after unwind.
                trigger();
            },
        );

        #[cfg(debug_assertions)]
        {
            assert_eq!(*inner_count.borrow(), 2);
            assert_eq!(*outer_count.borrow(), 2);
        }
        #[cfg(not(debug_assertions))]
        {
            assert_eq!(*inner_count.borrow(), 0);
            assert_eq!(*outer_count.borrow(), 0);
        }
    }
}
