use crate::input::event::{PointerEvent, UiEvent};
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{BoxConstraints, ChildMeasurer, LayoutError, ParentLayout, Point, Rect, Size};
use crate::scene::primitive::Primitive;
use crate::text::TextMetrics;
use crate::view::{AnyView, BuildCx, Component, PaintPhase, View};
use std::rc::Rc;

type PointerCallback = Rc<dyn Fn(&PointerEvent, &mut EventCtx, Rect) -> EventHandled>;
type PaintOverlayCallback = Rc<dyn Fn(Rect, &TextMetrics) -> Vec<Primitive>>;

/// Transparent single-child wrapper for pointer observation, capture-phase
/// drag gestures, and post-child overlay primitives.
#[derive(Clone)]
pub struct PointerListener {
    on_pointer: Option<PointerCallback>,
    paint_after_children: Option<PaintOverlayCallback>,
    child: Option<View>,
}

impl PointerListener {
    /// Creates an empty pointer listener with no child or callbacks.
    pub fn new() -> Self {
        Self {
            on_pointer: None,
            paint_after_children: None,
            child: None,
        }
    }

    /// Sets the transparently laid-out single child.
    pub fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }

    /// Handles pointer events delivered during capture, target, or bubble phases.
    pub fn on_pointer(
        mut self,
        callback: impl Fn(&PointerEvent, &mut EventCtx, Rect) -> EventHandled + 'static,
    ) -> Self {
        self.on_pointer = Some(Rc::new(callback));
        self
    }

    /// Emits overlay primitives painted after the child tree in `rect`.
    pub fn paint_after_children(
        mut self,
        callback: impl Fn(Rect, &TextMetrics) -> Vec<Primitive> + 'static,
    ) -> Self {
        self.paint_after_children = Some(Rc::new(callback));
        self
    }
}

impl Default for PointerListener {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for PointerListener {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::new(self.clone(), self.child.iter().cloned().collect(), None)
    }
}

impl crate::WithChildren for PointerListener {
    type Capability = crate::SingleChild;
    fn with_children(
        mut self,
        children: crate::Children,
    ) -> Result<Self, crate::ChildConstructionError> {
        children.into_single("PointerListener", &mut self.child)?;
        Ok(self)
    }
}

impl AnyView for PointerListener {
    fn layout(
        &self,
        constraints: BoxConstraints,
        children: &mut dyn ChildMeasurer,
        _metrics: &TextMetrics,
    ) -> Result<ParentLayout, LayoutError> {
        constraints.validate()?;
        if children.len() > 1 {
            return Err(LayoutError::InvalidChildIndex);
        }
        let size = if children.len() == 1 {
            children.measure(0, constraints)?
        } else {
            constraints.constrain(Size::ZERO)
        };
        Ok(ParentLayout {
            size,
            placements: if children.len() == 1 {
                vec![(0, Point::ZERO)]
            } else {
                Vec::new()
            },
            diagnostics: Vec::new(),
        })
    }

    fn paint_primitives_for_phase(
        &self,
        phase: PaintPhase,
        rect: Rect,
        metrics: &TextMetrics,
    ) -> Vec<Primitive> {
        if phase != PaintPhase::AfterChildren {
            return Vec::new();
        }
        self.paint_after_children
            .as_ref()
            .map_or_else(Vec::new, |callback| callback(rect, metrics))
    }

    fn hit_test(&self, point: Point, rect: Rect) -> bool {
        rect.contains(point)
    }

    fn handle_event(&self, event: &UiEvent, ctx: &mut EventCtx, rect: Rect) -> EventHandled {
        if let UiEvent::Pointer(pointer) = event
            && let Some(callback) = &self.on_pointer
        {
            callback(pointer, ctx, rect)
        } else {
            EventHandled::Ignored
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PointerListener;
    use crate::SizedBox;
    use crate::input::event::{PointerButton, PointerPhase, UiEvent};
    use crate::input::event_ctx::EventHandled;
    use crate::layout::{Point, Size};
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::view::{BuildCx, Component, View};
    use crate::widgets::InteractiveRegion;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::time::Instant;

    #[derive(Clone)]
    struct CaptureHandoffHost {
        activated: Rc<Cell<usize>>,
        drag_origin: Rc<RefCell<Option<Point>>>,
        dragging: Rc<Cell<bool>>,
    }

    impl Component for CaptureHandoffHost {
        fn build(&self, _cx: &mut BuildCx) -> View {
            let activated = self.activated.clone();
            let drag_origin = self.drag_origin.clone();
            let dragging = self.dragging.clone();

            crate::view! {
                PointerListener::new().on_pointer(move |pointer, ctx, _rect| {
                    match pointer.phase {
                        PointerPhase::Down if ctx.is_capture_phase() => {
                            *drag_origin.borrow_mut() = Some(pointer.position);
                            dragging.set(false);
                            EventHandled::Ignored
                        }
                        PointerPhase::Move if drag_origin.borrow().is_some() => {
                            let origin = drag_origin.borrow().unwrap();
                            let dy = (pointer.position.y - origin.y).abs();
                            if !dragging.get() && dy >= 6.0 {
                                dragging.set(true);
                                ctx.capture_pointer(pointer.pointer_id);
                                return EventHandled::Handled;
                            }
                            if dragging.get() {
                                EventHandled::Handled
                            } else {
                                EventHandled::Ignored
                            }
                        }
                        PointerPhase::Up if dragging.get() => {
                            *drag_origin.borrow_mut() = None;
                            dragging.set(false);
                            ctx.release_pointer(pointer.pointer_id);
                            EventHandled::Handled
                        }
                        PointerPhase::Up | PointerPhase::Cancel => {
                            *drag_origin.borrow_mut() = None;
                            dragging.set(false);
                            EventHandled::Ignored
                        }
                        _ => EventHandled::Ignored,
                    }
                }) => {
                    SizedBox::new(Size::new(120.0, 40.0)).expect("size") => {
                        InteractiveRegion::new()
                            .on_activate(move |_| activated.set(activated.get() + 1))
                            .child(SizedBox::new(Size::new(120.0, 40.0)).expect("inner"));
                    }
                }
            }
        }
    }

    #[test]
    fn capture_handoff_cancels_child_interactive_region_so_next_click_activates() {
        let host = CaptureHandoffHost {
            activated: Rc::new(Cell::new(0)),
            drag_origin: Rc::new(RefCell::new(None)),
            dragging: Rc::new(Cell::new(false)),
        };
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(200, 100, 1.0));
        runtime.set_root(host.clone());
        runtime.update(Instant::now());

        let press_pt = Point::new(40.0, 20.0);
        let drag_pt = Point::new(40.0, 32.0);
        runtime.dispatch(UiEvent::Pointer(crate::input::event::PointerEvent::new(
            press_pt,
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        runtime.dispatch(UiEvent::Pointer(crate::input::event::PointerEvent::new(
            drag_pt,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )));
        runtime.dispatch(UiEvent::Pointer(crate::input::event::PointerEvent::new(
            drag_pt,
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )));
        runtime.update(Instant::now());
        assert_eq!(host.activated.get(), 0, "drag release must not click child");

        // A normal click afterward must still activate InteractiveRegion (not stuck pressed/captured).
        runtime.dispatch(UiEvent::Pointer(crate::input::event::PointerEvent::new(
            press_pt,
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        runtime.dispatch(UiEvent::Pointer(crate::input::event::PointerEvent::new(
            press_pt,
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )));
        runtime.update(Instant::now());
        assert_eq!(host.activated.get(), 1);
    }
}
