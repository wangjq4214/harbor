use crate::construction::{ChildConstructionError, Children, SingleChild, WithChildren};
use crate::input::event::{PointerButton, PointerPhase};
use crate::input::event_ctx::EventHandled;
use crate::layout::Point;
use crate::scene::primitive::Primitive;
use crate::text::TextMetrics;
use crate::view::{BuildCx, Component, View};
use crate::widgets::PointerListener;
use std::cell::RefCell;
use std::rc::Rc;

/// Default pointer travel in logical pixels before a press becomes an active drag.
pub const DEFAULT_DRAG_THRESHOLD_DP: f32 = 6.0;

#[derive(Clone, Copy, Debug)]
struct DragSession {
    pointer_id: u64,
    origin: Point,
    active: bool,
}

#[derive(Default)]
struct DragState {
    session: Option<DragSession>,
    captured_pointer: Option<u64>,
}

type CanStartFn = Rc<dyn Fn(Point) -> bool>;
type StartFn = Rc<dyn Fn(Point, Point)>;
type MoveFn = Rc<dyn Fn(Point)>;
type EndFn = Rc<dyn Fn(Point)>;
type CancelFn = Rc<dyn Fn()>;
type PaintOverlayFn = Rc<dyn Fn(crate::layout::Rect, &TextMetrics) -> Vec<Primitive>>;

/// Generic threshold-gated pointer drag gesture recognizer built over [`PointerListener`].
///
/// Tracks press origin, activates once pointer travel reaches `threshold`, pairs
/// `capture_pointer` / `release_pointer` across `Up` / `Cancel` / conflicting `Down`,
/// and invokes lifecycle callbacks without encoding domain drop policy.
#[derive(Clone)]
pub struct DragRecognizer {
    threshold: f32,
    button: PointerButton,
    capture_phase: bool,
    capture_on_unhandled_press: bool,
    on_press: Option<CanStartFn>,
    on_start: Option<StartFn>,
    on_move: Option<MoveFn>,
    on_end: Option<EndFn>,
    on_cancel: Option<CancelFn>,
    paint_after_children: Option<PaintOverlayFn>,
    child: Option<View>,
}

impl Default for DragRecognizer {
    fn default() -> Self {
        Self::new()
    }
}

impl DragRecognizer {
    pub fn new() -> Self {
        Self {
            threshold: DEFAULT_DRAG_THRESHOLD_DP,
            button: PointerButton::Left,
            capture_phase: true,
            capture_on_unhandled_press: false,
            on_press: None,
            on_start: None,
            on_move: None,
            on_end: None,
            on_cancel: None,
            paint_after_children: None,
            child: None,
        }
    }

    pub fn threshold(mut self, threshold: f32) -> Result<Self, crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar("DragRecognizer.threshold", threshold)?;
        self.threshold = threshold;
        Ok(self)
    }

    pub fn button(mut self, button: PointerButton) -> Self {
        self.button = button;
        self
    }

    pub fn capture_phase(mut self, capture_phase: bool) -> Self {
        self.capture_phase = capture_phase;
        self
    }

    /// Captures the pointer on an unhandled `Down` so dragging off a small handle in a
    /// single `Move` still activates the gesture, while sub-threshold `Up` releases capture.
    pub fn capture_on_unhandled_press(mut self, enabled: bool) -> Self {
        self.capture_on_unhandled_press = enabled;
        self
    }

    /// Optional predicate evaluated on pointer down; returning `false` suppresses the drag press.
    pub fn on_press(mut self, callback: impl Fn(Point) -> bool + 'static) -> Self {
        self.on_press = Some(Rc::new(callback));
        self
    }

    pub fn on_start(mut self, callback: impl Fn(Point, Point) + 'static) -> Self {
        self.on_start = Some(Rc::new(callback));
        self
    }

    pub fn on_move(mut self, callback: impl Fn(Point) + 'static) -> Self {
        self.on_move = Some(Rc::new(callback));
        self
    }

    pub fn on_end(mut self, callback: impl Fn(Point) + 'static) -> Self {
        self.on_end = Some(Rc::new(callback));
        self
    }

    pub fn on_cancel(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_cancel = Some(Rc::new(callback));
        self
    }

    pub fn paint_after_children(
        mut self,
        callback: impl Fn(crate::layout::Rect, &TextMetrics) -> Vec<Primitive> + 'static,
    ) -> Self {
        self.paint_after_children = Some(Rc::new(callback));
        self
    }

    pub fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }
}

impl WithChildren for DragRecognizer {
    type Capability = SingleChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        children.into_single("DragRecognizer", &mut self.child)?;
        Ok(self)
    }
}

impl Component for DragRecognizer {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx
            .use_state(|| Rc::new(RefCell::new(DragState::default())))
            .read()
            .clone();
        let threshold = self.threshold;
        let button = self.button;
        let capture_phase = self.capture_phase;
        let capture_on_unhandled_press = self.capture_on_unhandled_press;
        let on_press = self.on_press.clone();
        let on_start = self.on_start.clone();
        let on_move = self.on_move.clone();
        let on_end = self.on_end.clone();
        let on_cancel = self.on_cancel.clone();

        let mut listener =
            PointerListener::new().on_pointer(move |pointer, ctx, _rect| match pointer.phase {
                PointerPhase::Down
                    if pointer.button == button
                        && if ctx.is_target_phase() {
                            capture_on_unhandled_press
                        } else {
                            ctx.is_capture_phase() != capture_phase
                        } =>
                {
                    if capture_on_unhandled_press {
                        let existing_matches = {
                            let mut st = state.borrow_mut();
                            let matches = st
                                .session
                                .is_some_and(|session| session.pointer_id == pointer.pointer_id);
                            if !matches && let Some(prev) = st.session.take() {
                                if prev.active
                                    && let Some(on_cancel) = &on_cancel
                                {
                                    drop(st);
                                    on_cancel();
                                    st = state.borrow_mut();
                                }
                                if st.captured_pointer == Some(prev.pointer_id) {
                                    st.captured_pointer = None;
                                    ctx.release_pointer(prev.pointer_id);
                                }
                            }
                            matches
                        };
                        let should_capture = if existing_matches {
                            true
                        } else {
                            let allow = on_press
                                .as_ref()
                                .is_none_or(|predicate| predicate(pointer.position));
                            if allow {
                                state.borrow_mut().session = Some(DragSession {
                                    pointer_id: pointer.pointer_id,
                                    origin: pointer.position,
                                    active: false,
                                });
                            }
                            allow
                        };
                        if should_capture {
                            state.borrow_mut().captured_pointer = Some(pointer.pointer_id);
                            ctx.capture_pointer(pointer.pointer_id);
                            return EventHandled::Handled;
                        }
                        EventHandled::Ignored
                    } else {
                        let mut st = state.borrow_mut();
                        if st.captured_pointer == Some(pointer.pointer_id) {
                            st.captured_pointer = None;
                            ctx.release_pointer(pointer.pointer_id);
                        }
                        EventHandled::Ignored
                    }
                }
                PointerPhase::Down
                    if pointer.button == button
                        && if ctx.is_target_phase() {
                            !capture_on_unhandled_press
                        } else {
                            ctx.is_capture_phase() == capture_phase
                        } =>
                {
                    {
                        let mut st = state.borrow_mut();
                        if let Some(prev) = st.session.take() {
                            if prev.active
                                && let Some(on_cancel) = &on_cancel
                            {
                                drop(st);
                                on_cancel();
                                st = state.borrow_mut();
                            }
                            if st.captured_pointer == Some(prev.pointer_id) {
                                st.captured_pointer = None;
                                ctx.release_pointer(prev.pointer_id);
                            }
                        }
                    }
                    let allow = on_press
                        .as_ref()
                        .is_none_or(|predicate| predicate(pointer.position));
                    if allow {
                        state.borrow_mut().session = Some(DragSession {
                            pointer_id: pointer.pointer_id,
                            origin: pointer.position,
                            active: false,
                        });
                    }
                    EventHandled::Ignored
                }
                PointerPhase::Move => {
                    let mut start_points = None;
                    let mut moved = false;
                    {
                        let mut st = state.borrow_mut();
                        if let Some(mut session) = st.session
                            && session.pointer_id == pointer.pointer_id
                        {
                            if !session.active {
                                let dx = pointer.position.x - session.origin.x;
                                let dy = pointer.position.y - session.origin.y;
                                if (dx * dx + dy * dy).sqrt() >= threshold {
                                    session.active = true;
                                    st.captured_pointer = Some(pointer.pointer_id);
                                    ctx.capture_pointer(pointer.pointer_id);
                                    start_points = Some((session.origin, pointer.position));
                                    moved = true;
                                }
                            } else {
                                moved = true;
                            }
                            st.session = Some(session);
                        }
                    }
                    if let Some((origin, current)) = start_points
                        && let Some(on_start) = &on_start
                    {
                        on_start(origin, current);
                    }
                    if moved {
                        if let Some(on_move) = &on_move {
                            on_move(pointer.position);
                        }
                        ctx.invalidate_paint();
                        EventHandled::Handled
                    } else {
                        EventHandled::Ignored
                    }
                }
                PointerPhase::Up if pointer.button == button => {
                    let (was_active, was_captured) = {
                        let mut st = state.borrow_mut();
                        let matched = st
                            .session
                            .is_some_and(|session| session.pointer_id == pointer.pointer_id);
                        let was_active = if matched {
                            st.session.take().is_some_and(|s| s.active)
                        } else {
                            false
                        };
                        let was_captured = if st.captured_pointer == Some(pointer.pointer_id) {
                            st.captured_pointer = None;
                            true
                        } else {
                            false
                        };
                        (was_active, was_captured)
                    };
                    if was_active {
                        if was_captured {
                            ctx.release_pointer(pointer.pointer_id);
                        }
                        ctx.invalidate_paint();
                        if let Some(on_end) = &on_end {
                            on_end(pointer.position);
                        }
                        EventHandled::Handled
                    } else {
                        if was_captured {
                            ctx.release_pointer(pointer.pointer_id);
                            ctx.invalidate_paint();
                            return EventHandled::Handled;
                        }
                        EventHandled::Ignored
                    }
                }
                PointerPhase::Cancel => {
                    let (had_press, was_active, was_captured) = {
                        let mut st = state.borrow_mut();
                        let matched = st
                            .session
                            .is_some_and(|session| session.pointer_id == pointer.pointer_id);
                        let was_active = if matched {
                            st.session.take().is_some_and(|s| s.active)
                        } else {
                            false
                        };
                        let was_captured = if st.captured_pointer == Some(pointer.pointer_id) {
                            st.captured_pointer = None;
                            true
                        } else {
                            false
                        };
                        (matched, was_active, was_captured)
                    };
                    if had_press || was_captured {
                        if was_captured {
                            ctx.release_pointer(pointer.pointer_id);
                        }
                        if was_active || was_captured {
                            ctx.invalidate_paint();
                        }
                        if was_active && let Some(on_cancel) = &on_cancel {
                            on_cancel();
                        }
                        EventHandled::Handled
                    } else {
                        EventHandled::Ignored
                    }
                }
                _ => EventHandled::Ignored,
            });
        if let Some(paint) = &self.paint_after_children {
            let paint = paint.clone();
            listener = listener.paint_after_children(move |rect, metrics| paint(rect, metrics));
        }
        if let Some(child) = &self.child {
            listener = listener.child(child.clone());
        }
        listener.build(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SizedBox;
    use crate::input::event::{PointerEvent, UiEvent};
    use crate::layout::Size;
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use std::cell::Cell;
    use std::time::Instant;

    #[test]
    fn drag_recognizer_gates_on_threshold_captures_pointer_and_handles_cancel_and_end() {
        let starts = Rc::new(Cell::new(0));
        let moves = Rc::new(Cell::new(0));
        let ends = Rc::new(Cell::new(0));
        let cancels = Rc::new(Cell::new(0));

        let s = starts.clone();
        let m = moves.clone();
        let e = ends.clone();
        let c = cancels.clone();

        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(200, 200, 1.0));
        runtime.set_root(move |_cx: &mut BuildCx| {
            let s = s.clone();
            let m = m.clone();
            let e = e.clone();
            let c = c.clone();
            crate::view! {
                DragRecognizer::new()
                    .threshold(6.0)
                    .unwrap()
                    .on_start(move |_, _| s.set(s.get() + 1))
                    .on_move(move |_| m.set(m.get() + 1))
                    .on_end(move |_| e.set(e.get() + 1))
                    .on_cancel(move || c.set(c.get() + 1)) => {
                    SizedBox::new(Size::new(200.0, 200.0)).unwrap();
                }
            }
        });
        runtime.update(Instant::now());

        // Sub-threshold move + up does not start drag or capture pointer.
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(20.0, 20.0),
            PointerPhase::Down,
            PointerButton::Left,
            7,
        )));
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(22.0, 22.0),
            PointerPhase::Move,
            PointerButton::Left,
            7,
        )));
        assert!(runtime.input().captor(7).is_none());
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(22.0, 22.0),
            PointerPhase::Up,
            PointerButton::Left,
            7,
        )));
        assert_eq!(
            (starts.get(), moves.get(), ends.get(), cancels.get()),
            (0, 0, 0, 0)
        );

        // Crossing threshold captures pointer once and invokes on_end on Up.
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(20.0, 20.0),
            PointerPhase::Down,
            PointerButton::Left,
            7,
        )));
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(20.0, 30.0),
            PointerPhase::Move,
            PointerButton::Left,
            7,
        )));
        assert!(runtime.input().captor(7).is_some());
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(20.0, 40.0),
            PointerPhase::Move,
            PointerButton::Left,
            7,
        )));
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(20.0, 40.0),
            PointerPhase::Up,
            PointerButton::Left,
            7,
        )));
        assert!(runtime.input().captor(7).is_none());
        assert_eq!(
            (starts.get(), moves.get(), ends.get(), cancels.get()),
            (1, 2, 1, 0)
        );

        // Cancel releases captured pointer and invokes on_cancel.
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(20.0, 20.0),
            PointerPhase::Down,
            PointerButton::Left,
            8,
        )));
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(20.0, 30.0),
            PointerPhase::Move,
            PointerButton::Left,
            8,
        )));
        assert!(runtime.input().captor(8).is_some());
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(20.0, 30.0),
            PointerPhase::Cancel,
            PointerButton::Left,
            8,
        )));
        assert!(runtime.input().captor(8).is_none());
        assert_eq!(cancels.get(), 1);
    }

    #[test]
    fn capture_on_unhandled_press_drags_outside_small_handle_and_releases_on_short_click() {
        let starts = Rc::new(Cell::new(0));
        let moves = Rc::new(Cell::new(0));
        let ends = Rc::new(Cell::new(0));

        let s = starts.clone();
        let m = moves.clone();
        let e = ends.clone();

        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(200, 200, 1.0));
        runtime.set_root(move |_cx: &mut BuildCx| {
            let s = s.clone();
            let m = m.clone();
            let e = e.clone();
            crate::view! {
                crate::Align::new(crate::Alignment2D::new(
                    crate::PositionAlignment::Center,
                    crate::PositionAlignment::Start,
                ))
                .loose() => {
                    DragRecognizer::new()
                        .threshold(6.0)
                        .unwrap()
                        .capture_on_unhandled_press(true)
                        .on_start(move |_, _| s.set(s.get() + 1))
                        .on_move(move |_| m.set(m.get() + 1))
                        .on_end(move |_| e.set(e.get() + 1)) => {
                        SizedBox::new(Size::new(40.0, 10.0)).unwrap();
                    }
                }
            }
        });
        runtime.update(Instant::now());

        // Press inside the top-center handle (x=100, y=5) and release without crossing threshold.
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(100.0, 5.0),
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        assert!(runtime.input().captor(1).is_some());
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(102.0, 6.0),
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )));
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(102.0, 6.0),
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )));
        assert!(runtime.input().captor(1).is_none());
        assert_eq!((starts.get(), moves.get(), ends.get()), (0, 0, 0));

        // Press inside the handle and jump straight outside its bounds in one Move event.
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(100.0, 5.0),
            PointerPhase::Down,
            PointerButton::Left,
            2,
        )));
        assert!(runtime.input().captor(2).is_some());
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(160.0, 150.0),
            PointerPhase::Move,
            PointerButton::Left,
            2,
        )));
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(160.0, 150.0),
            PointerPhase::Up,
            PointerButton::Left,
            2,
        )));
        assert!(runtime.input().captor(2).is_none());
        assert_eq!((starts.get(), moves.get(), ends.get()), (1, 1, 1));
    }
}
