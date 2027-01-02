use crate::construction::{ChildConstructionError, Children, SingleChild, WithChildren};
use crate::layout::{
    BoxConstraints, ChildMeasurer, LayoutConfigError, LayoutError, ParentLayout, Point, Rect, Size,
};
use crate::scene::primitive::Color;
use crate::text::TextMetrics;
use crate::theme::ColorConfigError;
use crate::view::{AnyView, BuildCx, Component, View};
use crate::widgets::Portal;
use std::rc::Rc;

/// Anchor target for [`AnchoredOverlay`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OverlayAnchor {
    /// Preferred top-left screen coordinate, flipping/clamping inside viewport bounds.
    Point(Point),
    /// Preferred target rectangle; overlay opens below-start and flips above if needed.
    Rect(Rect),
}

impl From<Point> for OverlayAnchor {
    fn from(point: Point) -> Self {
        Self::Point(point)
    }
}

impl From<Rect> for OverlayAnchor {
    fn from(rect: Rect) -> Self {
        Self::Rect(rect)
    }
}

/// Portal-mounted overlay positioned relative to a [`Point`] or [`Rect`] anchor
/// with automatic viewport clamping/flipping and optional outside-click/Escape dismissal.
#[derive(Clone)]
pub struct AnchoredOverlay {
    anchor: OverlayAnchor,
    margin: f32,
    rect_gap: f32,
    modal: bool,
    barrier: bool,
    barrier_color: Color,
    dismiss_on_escape: bool,
    on_dismiss: Option<Rc<dyn Fn()>>,
    child: Option<View>,
}

impl AnchoredOverlay {
    pub fn new(anchor: impl Into<OverlayAnchor>) -> Self {
        Self {
            anchor: anchor.into(),
            margin: 8.0,
            rect_gap: 4.0,
            modal: false,
            barrier: true,
            barrier_color: Color::TRANSPARENT,
            dismiss_on_escape: true,
            on_dismiss: None,
            child: None,
        }
    }

    pub fn point(point: Point) -> Self {
        Self::new(OverlayAnchor::Point(point))
    }

    pub fn rect(rect: Rect) -> Self {
        Self::new(OverlayAnchor::Rect(rect))
    }

    pub fn margin(mut self, margin: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("AnchoredOverlay.margin", margin)?;
        self.margin = margin;
        Ok(self)
    }

    pub fn rect_gap(mut self, gap: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("AnchoredOverlay.rect_gap", gap)?;
        self.rect_gap = gap;
        Ok(self)
    }

    pub fn modal(mut self, enabled: bool) -> Self {
        self.modal = enabled;
        self
    }

    pub fn barrier(mut self, enabled: bool) -> Self {
        self.barrier = enabled;
        self
    }

    pub fn barrier_color(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("AnchoredOverlay.barrier_color", color)?;
        self.barrier_color = color;
        Ok(self)
    }

    pub fn dismiss_on_escape(mut self, enabled: bool) -> Self {
        self.dismiss_on_escape = enabled;
        self
    }

    pub fn on_dismiss(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(callback));
        self
    }

    pub fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }
}

impl WithChildren for AnchoredOverlay {
    type Capability = SingleChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        children.into_single("AnchoredOverlay", &mut self.child)?;
        Ok(self)
    }
}

impl Component for AnchoredOverlay {
    fn build(&self, cx: &mut BuildCx) -> View {
        let Some(content) = self.child.clone() else {
            return Portal::new().build(cx);
        };
        let content = self.wrap_dismiss(content);
        let positioned = View::new(
            AnchoredPositioner {
                anchor: self.anchor,
                margin: self.margin,
                rect_gap: self.rect_gap,
            },
            vec![content],
            None,
        );
        super::overlay_shell::portal_overlay_shell(
            self.modal,
            self.barrier,
            self.barrier_color,
            true,
            self.on_dismiss.clone(),
            positioned,
        )
    }
}

impl AnchoredOverlay {
    fn wrap_dismiss(&self, content: View) -> View {
        super::overlay_shell::wrap_escape_dismiss(
            content,
            self.dismiss_on_escape,
            self.on_dismiss.clone(),
        )
    }
}

struct AnchoredPositioner {
    anchor: OverlayAnchor,
    margin: f32,
    rect_gap: f32,
}

impl AnyView for AnchoredPositioner {
    fn intrinsic_size(&self, constraints: BoxConstraints, _metrics: &TextMetrics) -> Size {
        constraints.fill_bounded(Size::ZERO)
    }

    fn layout(
        &self,
        constraints: BoxConstraints,
        children: &mut dyn ChildMeasurer,
        _metrics: &TextMetrics,
    ) -> Result<ParentLayout, LayoutError> {
        constraints.validate()?;
        let viewport_w = if constraints.max.width.is_finite() {
            constraints.max.width
        } else {
            0.0
        };
        let viewport_h = if constraints.max.height.is_finite() {
            constraints.max.height
        } else {
            0.0
        };
        let margin_x = self.margin.min(viewport_w / 4.0);
        let margin_y = self.margin.min(viewport_h / 4.0);
        let max_child_w = (viewport_w - margin_x * 2.0).max(0.0);
        let max_child_h = (viewport_h - margin_y * 2.0).max(0.0);
        let child_constraints = BoxConstraints::loose(Size::new(
            if constraints.max.width.is_finite() {
                max_child_w
            } else {
                f32::INFINITY
            },
            if constraints.max.height.is_finite() {
                max_child_h
            } else {
                f32::INFINITY
            },
        ));
        let child_size = if children.len() > 0 {
            children.measure(0, child_constraints)?
        } else {
            Size::ZERO
        };

        let clamp_x = |candidate: f32| {
            let max_x = (viewport_w - margin_x - child_size.width).max(margin_x);
            candidate.clamp(margin_x, max_x)
        };
        let clamp_y = |candidate: f32| {
            let max_y = (viewport_h - margin_y - child_size.height).max(margin_y);
            candidate.clamp(margin_y, max_y)
        };

        let origin = match self.anchor {
            OverlayAnchor::Point(pt) => {
                let x = if constraints.max.width.is_finite()
                    && pt.x + child_size.width > viewport_w - margin_x
                    && pt.x - child_size.width >= margin_x
                {
                    pt.x - child_size.width
                } else {
                    pt.x
                };
                let y = if constraints.max.height.is_finite()
                    && pt.y + child_size.height > viewport_h - margin_y
                    && pt.y - child_size.height >= margin_y
                {
                    pt.y - child_size.height
                } else {
                    pt.y
                };
                Point::new(
                    if constraints.max.width.is_finite() {
                        clamp_x(x)
                    } else {
                        x
                    },
                    if constraints.max.height.is_finite() {
                        clamp_y(y)
                    } else {
                        y
                    },
                )
            }
            OverlayAnchor::Rect(rect) => {
                let x = if constraints.max.width.is_finite() {
                    clamp_x(rect.min.x)
                } else {
                    rect.min.x
                };
                let below = rect.max.y + self.rect_gap;
                let above = rect.min.y - self.rect_gap - child_size.height;
                let y = if constraints.max.height.is_finite()
                    && below + child_size.height > viewport_h - margin_y
                    && above >= margin_y
                {
                    above
                } else {
                    below
                };
                Point::new(
                    x,
                    if constraints.max.height.is_finite() {
                        clamp_y(y)
                    } else {
                        y
                    },
                )
            }
        };

        Ok(ParentLayout {
            size: constraints.fill_bounded(child_size),
            placements: if children.len() > 0 {
                vec![(0, origin)]
            } else {
                Vec::new()
            },
            diagnostics: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ComponentExt as _;
    use crate::SizedBox;
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use std::time::Instant;

    #[test]
    fn anchored_overlay_flips_and_clamps_near_bottom_right_edge() {
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(400, 300, 1.0));
        runtime.set_root(|_cx: &mut BuildCx| {
            crate::view! {
                AnchoredOverlay::point(Point::new(380.0, 280.0)) => {
                    SizedBox::new(Size::new(120.0, 80.0))
                        .unwrap()
                        .keyed("popup-body");
                }
            }
        });
        runtime.update(Instant::now());
        let mut pending = vec![runtime.root_id().unwrap()];
        let mut rect = None;
        while let Some(id) = pending.pop() {
            let fiber = runtime.arena().get(id).unwrap();
            pending.extend_from_slice(fiber.children());
            if fiber.key().is_some_and(|k| k.text() == "popup-body") {
                rect = fiber.layout_rect();
                break;
            }
        }
        let rect = rect.expect("anchored popup rect");
        assert!(rect.min.x >= 8.0 && rect.max.x <= 392.0);
        assert!(rect.min.y >= 8.0 && rect.max.y <= 292.0);
        assert_eq!(rect.max.x, 380.0);
        assert_eq!(rect.max.y, 280.0);
    }

    #[test]
    fn modal_anchored_overlay_in_column_preserves_expanded_sibling_and_dismisses_outside() {
        use crate::input::event::{PointerButton, PointerEvent, PointerPhase, UiEvent};
        use crate::layout::CrossAxisAlignment;
        use crate::widgets::{Button, Column, Expanded};
        use std::cell::Cell;

        let behind_clicks = Rc::new(Cell::new(0));
        let dismissed = Rc::new(Cell::new(0));
        let bg = behind_clicks.clone();
        let dm = dismissed.clone();
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(400, 300, 1.0));
        runtime.set_root(move |_cx: &mut BuildCx| {
            let bg = bg.clone();
            let dm = dm.clone();
            crate::view! {
                Column::new().cross_axis_alignment(CrossAxisAlignment::Stretch) => {
                    Expanded::new().keyed("main-content") => {
                        Button::text("Behind").on_click(move |_| bg.set(bg.get() + 1));
                    }
                    AnchoredOverlay::point(Point::new(40.0, 40.0))
                        .modal(true)
                        .on_dismiss(move || dm.set(dm.get() + 1)) => {
                        SizedBox::new(Size::new(120.0, 80.0))
                            .unwrap()
                            .keyed("menu-body");
                    }
                }
            }
        });
        runtime.update(Instant::now());

        let mut pending = vec![runtime.root_id().unwrap()];
        let mut main_rect = None;
        let mut menu_rect = None;
        while let Some(id) = pending.pop() {
            let fiber = runtime.arena().get(id).unwrap();
            pending.extend_from_slice(fiber.children());
            match fiber.key().map(|k| k.text()) {
                Some("main-content") => main_rect = fiber.layout_rect(),
                Some("menu-body") => menu_rect = fiber.layout_rect(),
                _ => {}
            }
        }
        assert_eq!(
            main_rect,
            Some(Rect::from_min_size(Point::ZERO, Size::new(400.0, 300.0))),
            "modal AnchoredOverlay must stay portal-mounted and not shrink Expanded siblings"
        );
        assert_eq!(
            menu_rect,
            Some(Rect::from_min_size(
                Point::new(40.0, 40.0),
                Size::new(120.0, 80.0)
            ))
        );

        let outside = Point::new(300.0, 220.0);
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            outside,
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            outside,
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )));
        assert_eq!(dismissed.get(), 1);
        assert_eq!(behind_clicks.get(), 0);
    }
}
