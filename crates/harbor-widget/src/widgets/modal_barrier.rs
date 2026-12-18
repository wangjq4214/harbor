use crate::input::event::{PointerPhase, UiEvent};
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{BoxConstraints, Rect, Size};
use crate::scene::primitive::{Color, Primitive};
use crate::text::TextMetrics;
use crate::theme::ColorConfigError;
use crate::view::{BuildCx, Component, PrimitiveLeaf, View};
use std::rc::Rc;

/// Full-bounds pointer barrier for modal dialogs, menus, and popups.
///
/// Consumes pointer and pointer-boundary events so underlying content cannot be
/// hovered or clicked while an overlay is open, with optional scrim fill and
/// pointer-down dismissal.
#[derive(Clone)]
pub struct ModalBarrier {
    color: Color,
    block_scroll: bool,
    on_dismiss: Option<Rc<dyn Fn()>>,
}

impl Default for ModalBarrier {
    fn default() -> Self {
        Self::new()
    }
}

impl ModalBarrier {
    pub fn new() -> Self {
        Self {
            color: Color::TRANSPARENT,
            block_scroll: true,
            on_dismiss: None,
        }
    }

    pub fn color(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("ModalBarrier.color", color)?;
        self.color = color;
        Ok(self)
    }

    pub fn block_scroll(mut self, block: bool) -> Self {
        self.block_scroll = block;
        self
    }

    pub fn on_dismiss(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(callback));
        self
    }
}

impl Component for ModalBarrier {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::leaf(self.clone())
    }
}

impl PrimitiveLeaf for ModalBarrier {
    fn intrinsic_size(&self, constraints: BoxConstraints, _metrics: &TextMetrics) -> Size {
        let width = if constraints.max.width.is_finite() {
            constraints.max.width
        } else {
            0.0
        };
        let height = if constraints.max.height.is_finite() {
            constraints.max.height
        } else {
            0.0
        };
        constraints.constrain(Size::new(width, height))
    }

    fn paint_primitives(&self, rect: Rect, _metrics: &TextMetrics) -> Vec<Primitive> {
        if self.color.a > 0.0 {
            vec![Primitive::Quad {
                rect,
                color: self.color,
                corner_radius: 0.0,
            }]
        } else {
            Vec::new()
        }
    }

    fn handle_event(&self, event: &UiEvent, _ctx: &mut EventCtx, _rect: Rect) -> EventHandled {
        match event {
            UiEvent::Pointer(pointer) => {
                if !self.block_scroll
                    && matches!(
                        pointer.phase,
                        PointerPhase::WheelLine { .. } | PointerPhase::WheelPixel { .. }
                    )
                {
                    return EventHandled::Ignored;
                }
                if pointer.phase == PointerPhase::Down
                    && let Some(on_dismiss) = &self.on_dismiss
                {
                    on_dismiss();
                }
                EventHandled::Handled
            }
            UiEvent::PointerBoundary(_) => EventHandled::Handled,
            _ => EventHandled::Ignored,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::event::{
        PointerBoundaryEvent, PointerBoundaryKind, PointerButton, PointerEvent,
    };
    use crate::layout::Point;
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::widgets::{Button, Stack};
    use std::cell::Cell;
    use std::time::Instant;

    #[test]
    fn modal_barrier_blocks_underlying_clicks_and_invokes_dismiss() {
        let background_clicks = Rc::new(Cell::new(0));
        let dismissed = Rc::new(Cell::new(0));
        let bg = background_clicks.clone();
        let dm = dismissed.clone();
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(200, 200, 1.0));
        runtime.set_root(move |_cx: &mut BuildCx| {
            let bg = bg.clone();
            let dm = dm.clone();
            crate::view! {
                Stack::new() => {
                    Button::text("Behind").on_click(move |_| bg.set(bg.get() + 1));
                    ModalBarrier::new().on_dismiss(move || dm.set(dm.get() + 1));
                }
            }
        });
        runtime.update(Instant::now());

        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(16.0, 16.0),
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(16.0, 16.0),
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )));
        runtime.dispatch(UiEvent::PointerBoundary(PointerBoundaryEvent {
            pointer_id: 1,
            position: Some(Point::new(16.0, 16.0)),
            kind: PointerBoundaryKind::Leave,
        }));
        assert_eq!(dismissed.get(), 1);
        assert_eq!(background_clicks.get(), 0);
    }
}
