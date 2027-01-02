//! Two-child allocation and captured divider interaction, independent of application policy.
use std::{cell::Cell, rc::Rc};

use crate::{
    effects::CursorShape,
    input::{
        event::{PointerButton, PointerPhase, UiEvent},
        event_ctx::{EventCtx, EventHandled},
    },
    layout::{BoxConstraints, ChildMeasurer, LayoutError, ParentLayout, Point, Rect, Size},
    scene::primitive::Primitive,
    signal::Signal,
    text::TextMetrics,
    theme::SplitDividerStyle,
    view::{AnyView, BuildCx, Component, View},
};

/// Direction of child placement (horizontal means left/right).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SplitAxis {
    Horizontal,
    Vertical,
}

/// Retained ratio; cloning shares intent without owning either child's lifetime.
#[derive(Clone)]
pub struct SplitController {
    ratio: Signal<f32>,
    gesture: Rc<Cell<Option<(u64, f32, f32)>>>,
    hovered: Rc<Cell<bool>>,
}
impl SplitController {
    pub fn new(ratio: f32) -> Self {
        Self {
            ratio: Signal::new(normalize(ratio)),
            gesture: Rc::default(),
            hovered: Rc::default(),
        }
    }
    pub fn ratio(&self) -> f32 {
        *self.ratio.read()
    }
    /// Ignore invalid values; finite intent is clamped to 5%..95%.
    pub fn set_ratio(&self, ratio: f32) {
        if ratio.is_finite() && self.ratio() != normalize(ratio) {
            self.ratio.set(normalize(ratio));
        }
    }
}
fn normalize(ratio: f32) -> f32 {
    if ratio.is_finite() {
        ratio.clamp(0.05, 0.95)
    } else {
        0.5
    }
}

/// Bounded two-child split. The 6dp divider shrinks with the parent; each side
/// receives at least 24dp along the split when possible, otherwise half the
/// remaining space. Compression never changes the stored ratio. Not a focus stop.
#[derive(Clone)]
pub struct SplitPane {
    axis: SplitAxis,
    controller: SplitController,
    children: [View; 2],
    divider_style: SplitDividerStyle,
    on_ratio_commit: Option<Rc<dyn Fn(f32)>>,
    on_drag_start: Option<Rc<dyn Fn()>>,
    on_drag_end: Option<Rc<dyn Fn()>>,
    on_drag_cancel: Option<Rc<dyn Fn()>>,
}
impl SplitPane {
    pub fn new(
        axis: SplitAxis,
        controller: SplitController,
        first: impl crate::IntoChildView,
        second: impl crate::IntoChildView,
    ) -> Self {
        Self {
            axis,
            controller,
            children: [first.into_child_view(), second.into_child_view()],
            divider_style: SplitDividerStyle::default(),
            on_ratio_commit: None,
            on_drag_start: None,
            on_drag_end: None,
            on_drag_cancel: None,
        }
    }
    /// Invoked once when a pointer divider drag completes with a changed ratio.
    pub fn on_ratio_commit(mut self, callback: impl Fn(f32) + 'static) -> Self {
        self.on_ratio_commit = Some(Rc::new(callback));
        self
    }
    /// Invoked when a left-button divider drag gesture starts.
    pub fn on_drag_start(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_drag_start = Some(Rc::new(callback));
        self
    }
    /// Invoked when an active divider drag gesture ends via pointer release.
    pub fn on_drag_end(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_drag_end = Some(Rc::new(callback));
        self
    }
    /// Invoked when an active divider drag gesture is cancelled or unmounted.
    pub fn on_drag_cancel(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_drag_cancel = Some(Rc::new(callback));
        self
    }
    fn coordinate(&self, point: Point) -> f32 {
        match self.axis {
            SplitAxis::Horizontal => point.x,
            SplitAxis::Vertical => point.y,
        }
    }
    fn size(&self, main: f32, cross: f32) -> Size {
        match self.axis {
            SplitAxis::Horizontal => Size::new(main, cross),
            SplitAxis::Vertical => Size::new(cross, main),
        }
    }
    fn parts(&self, rect: Rect) -> (f32, f32, f32) {
        let extent = self.coordinate(rect.max) - self.coordinate(rect.min);
        let gutter = extent.clamp(0.0, 6.0);
        let available = (extent - gutter).max(0.0);
        let minimum = 24.0_f32.min(available / 2.0);
        let first = (available * self.controller.ratio()).clamp(minimum, available - minimum);
        (first, gutter, available)
    }
    fn divider(&self, rect: Rect) -> Rect {
        let (first, gutter, _) = self.parts(rect);
        match self.axis {
            SplitAxis::Horizontal => Rect::from_min_size(
                Point::new(rect.min.x + first, rect.min.y),
                Size::new(gutter, rect.size().height),
            ),
            SplitAxis::Vertical => Rect::from_min_size(
                Point::new(rect.min.x, rect.min.y + first),
                Size::new(rect.size().width, gutter),
            ),
        }
    }
}
impl Component for SplitPane {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(&self.controller.ratio);
        let mut built = self.clone();
        built.divider_style = cx.theme().divider;
        View::new(built, self.children.to_vec(), None)
    }
}
impl AnyView for SplitPane {
    fn layout(
        &self,
        constraints: BoxConstraints,
        children: &mut dyn ChildMeasurer,
        _: &TextMetrics,
    ) -> Result<ParentLayout, LayoutError> {
        constraints.validate()?;
        if children.len() != 2 {
            return Err(LayoutError::InvalidChildIndex);
        }
        let size = constraints.fill_bounded(Size::ZERO);
        let rect = Rect::from_min_size(Point::ZERO, size);
        let (first, gutter, available) = self.parts(rect);
        let cross = match self.axis {
            SplitAxis::Horizontal => size.height,
            SplitAxis::Vertical => size.width,
        };
        children.measure(0, BoxConstraints::tight(self.size(first, cross)))?;
        children.measure(
            1,
            BoxConstraints::tight(self.size(available - first, cross)),
        )?;
        let origin = match self.axis {
            SplitAxis::Horizontal => Point::new(first + gutter, 0.0),
            SplitAxis::Vertical => Point::new(0.0, first + gutter),
        };
        Ok(ParentLayout {
            size,
            placements: vec![(0, Point::ZERO), (1, origin)],
            diagnostics: Vec::new(),
        })
    }
    fn pointer_cursor(&self) -> Option<CursorShape> {
        (self.controller.hovered.get() || self.controller.gesture.get().is_some()).then_some(
            match self.axis {
                SplitAxis::Horizontal => CursorShape::ResizeHorizontal,
                SplitAxis::Vertical => CursorShape::ResizeVertical,
            },
        )
    }
    fn hit_test(&self, point: Point, rect: Rect) -> bool {
        rect.contains(point)
    }
    fn handle_event(&self, event: &UiEvent, ctx: &mut EventCtx, rect: Rect) -> EventHandled {
        let UiEvent::Pointer(pointer) = event else {
            return EventHandled::Ignored;
        };
        let hovered = self.divider(rect).contains(pointer.position);
        if self.controller.hovered.replace(hovered) != hovered
            && self.divider_style.hovered != self.divider_style.normal
        {
            ctx.invalidate_paint();
        }
        if let Some((id, grab, start_ratio)) = self.controller.gesture.get() {
            if id != pointer.pointer_id {
                return EventHandled::Ignored;
            }
            match pointer.phase {
                PointerPhase::Move => {
                    let (_, _, available) = self.parts(rect);
                    if available > 0.0 {
                        self.controller.set_ratio(
                            (self.coordinate(pointer.position) - self.coordinate(rect.min) - grab)
                                / available,
                        );
                    }
                    ctx.invalidate_layout();
                }
                PointerPhase::Up if pointer.button == PointerButton::Left => {
                    self.controller.gesture.set(None);
                    ctx.release_pointer(id);
                    let final_ratio = self.controller.ratio();
                    if (final_ratio - start_ratio).abs() > f32::EPSILON
                        && let Some(cb) = &self.on_ratio_commit
                    {
                        cb(final_ratio);
                    }
                    if let Some(cb) = &self.on_drag_end {
                        cb();
                    }
                }
                PointerPhase::Cancel => {
                    self.controller.gesture.set(None);
                    ctx.release_pointer(id);
                    if let Some(cb) = &self.on_drag_cancel {
                        cb();
                    }
                }
                _ => {}
            }
            return EventHandled::Handled;
        }
        if pointer.phase == PointerPhase::Down
            && pointer.button == PointerButton::Left
            && self.divider(rect).contains(pointer.position)
        {
            let grab = self.coordinate(pointer.position) - self.coordinate(self.divider(rect).min);
            self.controller
                .gesture
                .set(Some((pointer.pointer_id, grab, self.controller.ratio())));
            ctx.capture_pointer(pointer.pointer_id);
            if let Some(cb) = &self.on_drag_start {
                cb();
            }
            return EventHandled::Handled;
        }
        EventHandled::Ignored
    }
    fn paint_primitives(&self, rect: Rect, _metrics: &TextMetrics) -> Vec<Primitive> {
        let color = if self.controller.gesture.get().is_some() {
            self.divider_style.active
        } else if self.controller.hovered.get() {
            self.divider_style.hovered
        } else {
            self.divider_style.normal
        };
        if color.a <= 0.0 || self.divider_style.thickness <= 0.0 {
            return Vec::new();
        }
        let gutter = self.divider(rect);
        let thickness = self.divider_style.thickness;
        let line = match self.axis {
            SplitAxis::Horizontal => {
                let x = gutter.min.x + ((gutter.size().width - thickness).max(0.0)) * 0.5;
                Rect::from_min_size(
                    Point::new(x, gutter.min.y),
                    Size::new(thickness.min(gutter.size().width), gutter.size().height),
                )
            }
            SplitAxis::Vertical => {
                let y = gutter.min.y + ((gutter.size().height - thickness).max(0.0)) * 0.5;
                Rect::from_min_size(
                    Point::new(gutter.min.x, y),
                    Size::new(gutter.size().width, thickness.min(gutter.size().height)),
                )
            }
        };
        if line.size().width <= 0.0 || line.size().height <= 0.0 {
            return Vec::new();
        }
        vec![Primitive::quad(line, color, 0.0)]
    }
    fn unmount(&self) {
        let was_dragging = self.controller.gesture.replace(None).is_some();
        self.controller.hovered.set(false);
        if was_dragging && let Some(cb) = &self.on_drag_cancel {
            cb();
        }
    }
}
