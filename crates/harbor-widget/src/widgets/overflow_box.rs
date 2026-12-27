use crate::layout::configuration::validate_scalar;
use crate::layout::{BoxConstraints, LayoutConfigError, Point, Rect, Size};
use crate::scene::primitive::Primitive;
use crate::text::TextMetrics;
use crate::view::{AnyView, BuildCx, Component, View};

/// Single-child layout container that enforces fixed child axis sizes without
/// clamping to its own parent bounds.
///
/// Unlike [`super::SizedBox`], specified axes are forwarded verbatim to the
/// child's constraints even when they exceed the parent's maximum bounds,
/// while the `OverflowBox` itself reports a size constrained to the parent.
/// Pair with an ancestor clip (such as `DecoratedBox::clip_behavior`) when
/// revealing overflow incrementally.
#[derive(Clone)]
pub struct OverflowBox {
    requested_width: Option<f32>,
    requested_height: Option<f32>,
    child: Option<View>,
}

impl OverflowBox {
    /// Creates an `OverflowBox` enforcing both fixed `width` and `height` on its child.
    pub fn new(size: Size) -> Result<Self, LayoutConfigError> {
        Self::from_axes(Some(size.width), Some(size.height))
    }

    /// Creates an `OverflowBox` enforcing a fixed child `width` while inheriting height constraints.
    pub fn width(width: f32) -> Result<Self, LayoutConfigError> {
        Self::from_axes(Some(width), None)
    }

    /// Creates an `OverflowBox` enforcing a fixed child `height` while inheriting width constraints.
    pub fn height(height: f32) -> Result<Self, LayoutConfigError> {
        Self::from_axes(None, Some(height))
    }

    fn from_axes(width: Option<f32>, height: Option<f32>) -> Result<Self, LayoutConfigError> {
        if let Some(value) = width {
            validate_scalar("width", value)?;
        }
        if let Some(value) = height {
            validate_scalar("height", value)?;
        }
        Ok(Self {
            requested_width: width,
            requested_height: height,
            child: None,
        })
    }

    pub fn get_requested_width(&self) -> Option<f32> {
        self.requested_width
    }

    pub fn get_requested_height(&self) -> Option<f32> {
        self.requested_height
    }

    /// Replaces the optional content slot.
    pub fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }
}

impl Component for OverflowBox {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::new(self.clone(), self.child.iter().cloned().collect(), None)
    }
}

impl crate::WithChildren for OverflowBox {
    type Capability = crate::SingleChild;

    fn with_children(
        mut self,
        children: crate::Children,
    ) -> Result<Self, crate::ChildConstructionError> {
        children.into_single("OverflowBox", &mut self.child)?;
        Ok(self)
    }
}

impl AnyView for OverflowBox {
    fn intrinsic_size(&self, constraints: BoxConstraints, _metrics: &TextMetrics) -> Size {
        constraints.constrain(Size::new(
            self.requested_width.unwrap_or(0.0),
            self.requested_height.unwrap_or(0.0),
        ))
    }

    fn child_constraints(&self, mut constraints: BoxConstraints) -> BoxConstraints {
        if let Some(width) = self.requested_width {
            constraints.min.width = width;
            constraints.max.width = width;
        }
        if let Some(height) = self.requested_height {
            constraints.min.height = height;
            constraints.max.height = height;
        }
        constraints
    }

    fn layout_children(
        &self,
        constraints: BoxConstraints,
        child_sizes: &[Size],
        _metrics: &TextMetrics,
    ) -> (Size, Vec<Point>) {
        let size = constraints.constrain(child_sizes.first().copied().unwrap_or(Size::ZERO));
        (size, vec![Point::ZERO; child_sizes.len()])
    }

    fn paint_primitives(&self, _rect: Rect, _metrics: &TextMetrics) -> Vec<Primitive> {
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoration::{BoxDecoration, ClipBehavior};
    use crate::input::event::{PointerButton, PointerEvent, PointerPhase, UiEvent};
    use crate::layout::Point;
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::widgets::{Button, DecoratedBox, LayoutObserver, SizedBox, TextLabel};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::time::Instant;

    #[test]
    fn overflow_box_rejects_invalid_dimensions() {
        assert!(OverflowBox::width(-1.0).is_err());
        assert!(OverflowBox::height(f32::NAN).is_err());
        assert!(OverflowBox::new(Size::new(100.0, f32::INFINITY)).is_err());
    }

    #[test]
    fn overflow_box_forwards_unclamped_child_constraints_while_constraining_self() {
        let ob = OverflowBox::width(200.0).unwrap();
        let parent = BoxConstraints::tight(Size::new(56.0, 300.0));
        let child_c = ob.child_constraints(parent);
        assert_eq!(child_c.min, Size::new(200.0, 300.0));
        assert_eq!(child_c.max, Size::new(200.0, 300.0));

        let (own, positions) = ob.layout_children(
            parent,
            &[Size::new(200.0, 300.0)],
            &crate::runtime::DEFAULT_TEXT_METRICS,
        );
        assert_eq!(own, Size::new(56.0, 300.0));
        assert_eq!(positions, vec![Point::ZERO]);
    }

    #[test]
    fn clipped_overflow_box_keeps_child_layout_width_and_rejects_clipped_pointer_hits() {
        let child_rect = Rc::new(RefCell::new(None));
        let child_rect_obs = Rc::clone(&child_rect);
        let clicks = Rc::new(Cell::new(0u32));
        let clicks_cb = Rc::clone(&clicks);

        let root = DecoratedBox::new(BoxDecoration::new())
            .clip_behavior(ClipBehavior::AntiAlias)
            .child(
                SizedBox::new(Size::new(56.0, 40.0)).unwrap().child(
                    OverflowBox::width(200.0).unwrap().child(
                        LayoutObserver::new(move |rect| *child_rect_obs.borrow_mut() = Some(rect))
                            .child(
                                Button::new()
                                    .on_click(move |_| {
                                        clicks_cb.set(clicks_cb.get() + 1);
                                    })
                                    .child(TextLabel::new("Wide")),
                            ),
                    ),
                ),
            );

        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(400, 200, 1.0));
        runtime.set_root(root);
        let _ = runtime.update(Instant::now());

        let committed = child_rect.borrow().expect("child layout committed");
        assert_eq!(committed.size(), Size::new(200.0, 40.0));

        // Click inside the visible [0, 56] clip region hits the child button.
        for phase in [PointerPhase::Down, PointerPhase::Up] {
            let _ = runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
                Point::new(20.0, 20.0),
                phase,
                PointerButton::Left,
                1,
            )));
        }
        assert_eq!(clicks.get(), 1);

        // Click outside the [0, 56] clip region (at x = 150, still inside child's 200dp width) is clipped out.
        for phase in [PointerPhase::Down, PointerPhase::Up] {
            let _ = runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
                Point::new(150.0, 20.0),
                phase,
                PointerButton::Left,
                1,
            )));
        }
        assert_eq!(clicks.get(), 1);
    }
}
