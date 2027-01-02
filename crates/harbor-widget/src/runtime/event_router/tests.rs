//! Phase-level evidence complements the public mounted F11/F12 regressions.
use super::*;
use crate::IntoChildView;
use crate::input::event::{PointerButton, PointerEvent};
use crate::layout::{BoxConstraints, Rect, Size};
use crate::renderer::Viewport;
use crate::runtime::Runtime;
use crate::text::TextMetrics;
use crate::view::{AnyView, BuildCx, Component, View};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

type Step = (&'static str, EventPhase);

#[derive(Clone)]
struct TraceNode {
    name: &'static str,
    child: Option<View>,
    stop_at: Option<Step>,
    trace: Rc<RefCell<Vec<Step>>>,
}

impl Component for TraceNode {
    fn build(&self, _: &mut BuildCx) -> View {
        View::new(self.clone(), self.child.iter().cloned().collect(), None)
    }
}
impl AnyView for TraceNode {
    fn intrinsic_size(&self, constraints: BoxConstraints, _: &TextMetrics) -> Size {
        constraints.constrain(Size::new(80.0, 40.0))
    }

    fn hit_test(&self, point: Point, rect: Rect) -> bool {
        rect.contains(point)
    }

    fn handle_event(&self, event: &UiEvent, ctx: &mut EventCtx, _: Rect) -> EventHandled {
        let phase = if ctx.is_capture_phase() {
            EventPhase::Capture
        } else if self.child.is_some() {
            EventPhase::Bubble
        } else {
            EventPhase::Target
        };
        let step = (self.name, phase);
        self.trace.borrow_mut().push(step);
        let ordinal = self.trace.borrow().len() as u64;
        ctx.queue_external_input(ExternalDrawId::new(ordinal), event.clone());
        ctx.write_clipboard(format!("{}-{phase:?}", self.name));
        if self.stop_at == Some(step) {
            EventHandled::Handled
        } else {
            EventHandled::Ignored
        }
    }
}

#[test]
fn every_phase_honors_the_return_and_commits_the_delivered_prefix_once_without_paint() {
    let complete = [
        ("outer", EventPhase::Capture),
        ("inner", EventPhase::Capture),
        ("target", EventPhase::Target),
        ("inner", EventPhase::Bubble),
        ("outer", EventPhase::Bubble),
    ];
    for stop_at in complete.into_iter().map(Some).chain([None]) {
        let trace = Rc::new(RefCell::new(Vec::new()));
        let mut child = None;
        for name in ["target", "inner", "outer"] {
            child = Some(
                TraceNode {
                    name,
                    child,
                    stop_at,
                    trace: trace.clone(),
                }
                .into_child_view(),
            );
        }
        let mut rt = Runtime::new();
        rt.set_viewport(Viewport::new(100, 100, 1.0));
        rt.set_root(child.unwrap());
        rt.update(Instant::now());
        let event = UiEvent::Pointer(PointerEvent::new(
            Point::new(10.0, 10.0),
            PointerPhase::Move,
            PointerButton::Left,
            7,
        ));
        let effects = rt.dispatch(event.clone());
        let count = stop_at.map_or(complete.len(), |step| {
            complete.iter().position(|s| *s == step).unwrap() + 1
        });
        assert_eq!(&*trace.borrow(), &complete[..count], "stop at {stop_at:?}");
        assert!(
            !effects.request_redraw,
            "neither consumption nor clipboard requests paint"
        );
        let (name, phase) = complete[count - 1];
        assert_eq!(
            effects.clipboard,
            Some(crate::effects::ClipboardEffect::Write(format!(
                "{name}-{phase:?}"
            )))
        );
        let expected: Vec<_> = (1..=count as u64)
            .map(|id| (ExternalDrawId::new(id), event.clone()))
            .collect();
        assert_eq!(rt.drain_external_input(), expected);
        assert!(rt.drain_external_input().is_empty());
    }
}

#[test]
fn missing_handler_or_geometry_is_ignored_without_creating_commands() {
    let arena = FiberArena::new();
    let mut keys = slotmap::SlotMap::<FiberId, ()>::with_key();
    let dead = keys.insert(());
    let event = UiEvent::Focus(FocusEvent::Lost);
    let mut ctx = EventCtx::new();
    assert_eq!(
        EventRouter::invoke_handler(&arena, dead, &event, &mut ctx),
        EventHandled::Ignored
    );
    assert!(ctx.take_commands().is_empty());
}

#[test]
fn bare_modal_focus_scope_blocks_outside_pointer_and_hover_but_allows_inside() {
    use crate::input::event::{Key, KeyboardEvent, Modifiers, PointerBoundaryKind};
    use crate::widgets::{Button, Column, FocusScope, MouseRegion};
    use std::cell::Cell;

    let outside_clicks = Rc::new(Cell::new(0));
    let inside_clicks = Rc::new(Cell::new(0));
    let outside_enters = Rc::new(Cell::new(0));
    let outside_leaves = Rc::new(Cell::new(0));

    let oc = outside_clicks.clone();
    let ic = inside_clicks.clone();
    let oe = outside_enters.clone();
    let ol = outside_leaves.clone();

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(300, 200, 1.0));
    rt.set_root(move |_: &mut BuildCx| {
        let oc = oc.clone();
        let ic = ic.clone();
        let oe = oe.clone();
        let ol = ol.clone();
        crate::view! {
            Column::new() => {
                MouseRegion::new()
                    .on_enter(move |_| oe.set(oe.get() + 1))
                    .on_exit(move |_| ol.set(ol.get() + 1)) => {
                    Button::text("Outside").on_click(move |_| oc.set(oc.get() + 1));
                }
                FocusScope::new().modal(true) => {
                    Button::text("Inside").on_click(move |_| ic.set(ic.get() + 1));
                }
            }
        }
    });
    rt.update(Instant::now());

    // Hover and click outside the modal scope (top button).
    let outside_pt = Point::new(20.0, 10.0);
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        outside_pt,
        PointerPhase::Move,
        PointerButton::Left,
        1,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        outside_pt,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        outside_pt,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    assert_eq!(
        outside_enters.get(),
        0,
        "modal must block outside hover enter"
    );
    assert_eq!(outside_clicks.get(), 0, "modal must block outside clicks");

    // Hovering and clicking inside the modal scope works normally.
    // Find the inside button rect dynamically via tree search.
    let inside_rect = {
        let mut pending = vec![rt.root_id().unwrap()];
        let mut found = None;
        while let Some(id) = pending.pop() {
            let fiber = rt.arena().get(id).unwrap();
            if fiber.view.as_ref().is_some_and(|v| v.is_modal_scope()) {
                found = fiber
                    .children()
                    .first()
                    .and_then(|c| rt.arena().get(*c)?.layout_rect());
                break;
            }
            pending.extend_from_slice(fiber.children());
        }
        found.expect("inside button rect")
    };
    let inside_pt = Point::new(inside_rect.min.x + 10.0, inside_rect.min.y + 10.0);
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        inside_pt,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        inside_pt,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    assert_eq!(
        inside_clicks.get(),
        1,
        "modal must allow clicks inside scope"
    );

    // Leaving via PointerBoundary on an unhovered outside target stays clean.
    rt.dispatch(UiEvent::PointerBoundary(
        crate::input::event::PointerBoundaryEvent {
            pointer_id: 1,
            position: Some(outside_pt),
            kind: PointerBoundaryKind::Enter,
        },
    ));
    assert_eq!(outside_enters.get(), 0);
    assert_eq!(outside_leaves.get(), 0);

    // Ensure keyboard Tab moves focus inside the modal (no outside leak).
    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Tab,
        Modifiers::default(),
    )));
    let modal_id =
        EventRouter::active_modal_scope(rt.arena(), rt.root_id().unwrap()).expect("active modal");
    assert!(EventRouter::is_descendant_of(
        rt.arena(),
        rt.input().focused,
        modal_id
    ));
}

#[test]
fn bare_modal_focus_scope_blocks_outside_keyboard_shortcuts_and_traps_tab() {
    use crate::input::event::{Key, KeyboardEvent, Modifiers};
    use crate::widgets::{
        ActionHandler, ActionOutcome, Button, Column, FocusHandle, FocusScope, KeyChord,
        ShortcutMap,
    };
    use std::cell::Cell;

    let outside_clicks = Rc::new(Cell::new(0));
    let outside_shortcuts = Rc::new(Cell::new(0));
    let inside_clicks = Rc::new(Cell::new(0));
    let outside_focus = FocusHandle::new();
    let inside_focus_a = FocusHandle::new();
    let inside_focus_b = FocusHandle::new();

    let oc = outside_clicks.clone();
    let os = outside_shortcuts.clone();
    let ic = inside_clicks.clone();
    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(300, 200, 1.0));
    rt.set_root(move |_: &mut BuildCx| {
        let oc = oc.clone();
        let os = os.clone();
        let ic = ic.clone();
        crate::view! {
            ActionHandler::new(move |_: ()| {
                os.set(os.get() + 1);
                ActionOutcome::Consumed
            }) => ShortcutMap::new().bind(
                KeyChord::new(Key::Character('k'), Modifiers::default()),
                (),
            ) => Column::new() => {
                Button::text("Outside")
                    .focus_handle(outside_focus)
                    .on_click(move |_| oc.set(oc.get() + 1));
                FocusScope::new().modal(true) => {
                    Column::new() => {
                        Button::text("Inside A")
                            .focus_handle(inside_focus_a)
                            .on_click(move |_| ic.set(ic.get() + 1));
                        Button::text("Inside B").focus_handle(inside_focus_b);
                    }
                }
            }
        }
    });
    rt.request_focus(&outside_focus);
    rt.update(Instant::now());

    // Focused outside widget must not receive Enter or trigger shortcuts while modal is active.
    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Enter,
        Modifiers::default(),
    )));
    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Character('k'),
        Modifiers::default(),
    )));
    assert_eq!(
        outside_clicks.get(),
        0,
        "outside keyboard Enter must be blocked"
    );
    assert_eq!(
        outside_shortcuts.get(),
        0,
        "outside shortcut must be blocked while modal is active"
    );

    // Tab from outside focus jumps into and stays trapped inside the modal scope.
    let modal_id =
        EventRouter::active_modal_scope(rt.arena(), rt.root_id().unwrap()).expect("active modal");
    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Tab,
        Modifiers::default(),
    )));
    let first = rt.input().focused.expect("first modal focus");
    assert!(EventRouter::is_descendant_of(
        rt.arena(),
        Some(first),
        modal_id
    ));

    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Tab,
        Modifiers::default(),
    )));
    let second = rt.input().focused.expect("second modal focus");
    assert!(EventRouter::is_descendant_of(
        rt.arena(),
        Some(second),
        modal_id
    ));
    assert_ne!(first, second);

    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Tab,
        Modifiers::default(),
    )));
    assert_eq!(
        rt.input().focused,
        Some(first),
        "Tab must wrap inside modal"
    );

    // Inside focused button receives Enter normally.
    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Enter,
        Modifiers::default(),
    )));
    assert_eq!(inside_clicks.get(), 1, "inside Enter must be delivered");
}

#[test]
fn nested_modal_focus_scopes_let_inner_modal_block_outer_modal_siblings() {
    use crate::widgets::{Button, Column, FocusScope};
    use std::cell::Cell;

    let outer_clicks = Rc::new(Cell::new(0));
    let inner_clicks = Rc::new(Cell::new(0));
    let oc = outer_clicks.clone();
    let ic = inner_clicks.clone();

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(300, 200, 1.0));
    rt.set_root(move |_: &mut BuildCx| {
        let oc = oc.clone();
        let ic = ic.clone();
        crate::view! {
            FocusScope::new().modal(true) => {
                Column::new() => {
                    Button::text("Outer Sibling").on_click(move |_| oc.set(oc.get() + 1));
                    FocusScope::new().modal(true) => {
                        Button::text("Inner").on_click(move |_| ic.set(ic.get() + 1));
                    }
                }
            }
        }
    });
    rt.update(Instant::now());

    let outer_pt = Point::new(20.0, 10.0);
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        outer_pt,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        outer_pt,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    assert_eq!(
        outer_clicks.get(),
        0,
        "inner modal must block clicks on outer modal's sibling"
    );

    let inner_modal =
        EventRouter::active_modal_scope(rt.arena(), rt.root_id().unwrap()).expect("inner modal");
    let inner_rect = rt
        .arena()
        .get(inner_modal)
        .and_then(|f| f.children().first().copied())
        .and_then(|id| rt.arena().get(id)?.layout_rect())
        .expect("inner button rect");
    let inner_pt = Point::new(inner_rect.min.x + 10.0, inner_rect.min.y + 10.0);
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        inner_pt,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        inner_pt,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    assert_eq!(
        inner_clicks.get(),
        1,
        "inner modal must allow its own clicks"
    );
}

#[test]
fn portal_modal_blocks_outside_and_earlier_portal_but_allows_descendant_portal() {
    use crate::layout::Alignment2D;
    use crate::widgets::{Align, Button, Column, FocusScope, Portal, Stack};
    use std::cell::Cell;

    let bg_clicks = Rc::new(Cell::new(0));
    let early_portal_clicks = Rc::new(Cell::new(0));
    let child_portal_clicks = Rc::new(Cell::new(0));
    let bc = bg_clicks.clone();
    let ec = early_portal_clicks.clone();
    let cc = child_portal_clicks.clone();

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(300, 200, 1.0));
    rt.set_root(move |_: &mut BuildCx| {
        let bc = bc.clone();
        let ec = ec.clone();
        let cc = cc.clone();
        crate::view! {
            Stack::new() => {
                Button::text("Background").on_click(move |_| bc.set(bc.get() + 1));
                Portal::new() => {
                    Button::text("Earlier Portal").on_click(move |_| ec.set(ec.get() + 1));
                }
                Portal::new() => {
                    FocusScope::new().modal(true) => {
                        Column::new() => {
                            Button::text("Modal Body");
                            Portal::new() => {
                                Button::text("Child Portal")
                                    .on_click(move |_| cc.set(cc.get() + 1));
                            }
                        }
                    }
                }
            }
        }
    });
    rt.update(Instant::now());

    // The child portal is a descendant of the modal scope even though it renders in a Portal.
    let pt = Point::new(20.0, 10.0);
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        pt,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        pt,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    assert_eq!(child_portal_clicks.get(), 1);
    assert_eq!(early_portal_clicks.get(), 0);
    assert_eq!(bg_clicks.get(), 0);

    // Replace root with modal positioned at bottom-right so (20, 10) hits Earlier Portal
    // directly (not occluded by Modal Body), proving modal blocking rejects the earlier portal.
    let bc2 = bg_clicks.clone();
    let ec2 = early_portal_clicks.clone();
    rt.set_root(move |_: &mut BuildCx| {
        let bc2 = bc2.clone();
        let ec2 = ec2.clone();
        crate::view! {
            Stack::new() => {
                Button::text("Background").on_click(move |_| bc2.set(bc2.get() + 1));
                Portal::new() => {
                    Button::text("Earlier Portal").on_click(move |_| ec2.set(ec2.get() + 1));
                }
                Portal::new() => {
                    Align::new(Alignment2D::BOTTOM_RIGHT) => {
                        FocusScope::new().modal(true) => {
                            Button::text("Modal Body");
                        }
                    }
                }
            }
        }
    });
    rt.update(Instant::now());
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(20.0, 10.0),
        PointerPhase::Down,
        PointerButton::Left,
        2,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(20.0, 10.0),
        PointerPhase::Up,
        PointerButton::Left,
        2,
    )));
    assert_eq!(
        early_portal_clicks.get(),
        0,
        "modal portal must block earlier portal"
    );
    assert_eq!(bg_clicks.get(), 0, "modal portal must block background");
}

#[test]
fn modal_overlay_barrier_false_still_blocks_background_clicks_and_barrier_true_dismisses() {
    use crate::widgets::{Button, ModalOverlay, Stack};
    use std::cell::Cell;

    let bg_clicks = Rc::new(Cell::new(0));
    let dismissed = Rc::new(Cell::new(0));
    let bc = bg_clicks.clone();
    let dm = dismissed.clone();

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(300, 200, 1.0));
    rt.set_root(move |_: &mut BuildCx| {
        let bc = bc.clone();
        let dm = dm.clone();
        crate::view! {
            Stack::new() => {
                Button::text("Background").on_click(move |_| bc.set(bc.get() + 1));
                ModalOverlay::new()
                    .barrier(false)
                    .on_dismiss(move || dm.set(dm.get() + 1)) => {
                    Button::text("Ok");
                }
            }
        }
    });
    rt.update(Instant::now());

    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(5.0, 5.0),
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(5.0, 5.0),
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    assert_eq!(
        bg_clicks.get(),
        0,
        "ModalOverlay with barrier(false) must still block background clicks"
    );
    assert_eq!(dismissed.get(), 0);

    // With barrier(true), outside click hits ModalBarrier (inside modal scope) and dismisses.
    let bc2 = bg_clicks.clone();
    let dm2 = dismissed.clone();
    rt.set_root(move |_: &mut BuildCx| {
        let bc2 = bc2.clone();
        let dm2 = dm2.clone();
        crate::view! {
            Stack::new() => {
                Button::text("Background").on_click(move |_| bc2.set(bc2.get() + 1));
                ModalOverlay::new()
                    .barrier(true)
                    .on_dismiss(move || dm2.set(dm2.get() + 1)) => {
                    Button::text("Ok");
                }
            }
        }
    });
    rt.update(Instant::now());
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(5.0, 5.0),
        PointerPhase::Down,
        PointerButton::Left,
        2,
    )));
    assert_eq!(bg_clicks.get(), 0);
    assert_eq!(
        dismissed.get(),
        1,
        "ModalOverlay with barrier(true) must still dismiss on outside click"
    );
}
