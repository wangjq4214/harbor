use crate::construction::{ChildConstructionError, Children, SingleChild, WithChildren};
use crate::layout::{Alignment2D, Insets, LayoutConfigError};
use crate::scene::primitive::Color;
use crate::theme::ColorConfigError;
use crate::view::{BuildCx, Component, View};
use crate::widgets::{ConstrainedBox, FocusScope, Portal, align::Align};
use std::rc::Rc;

/// Domain-agnostic modal overlay shell: `Portal` + optional `ModalBarrier` +
/// `Align` + `ConstrainedBox` + `FocusScope::modal(true)` + optional `Escape` dismissal.
///
/// Applications supply their own visual surface (such as a glass or opaque panel)
/// as the single child.
#[derive(Clone)]
pub struct ModalOverlay {
    alignment: Alignment2D,
    insets: Insets,
    max_width: Option<f32>,
    max_height: Option<f32>,
    barrier: bool,
    barrier_color: Color,
    block_scroll: bool,
    dismiss_on_escape: bool,
    on_dismiss: Option<Rc<dyn Fn()>>,
    child: Option<View>,
}

impl Default for ModalOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl ModalOverlay {
    pub fn new() -> Self {
        Self {
            alignment: Alignment2D::CENTER,
            insets: Insets::all(12.0),
            max_width: None,
            max_height: None,
            barrier: true,
            barrier_color: Color::TRANSPARENT,
            block_scroll: true,
            dismiss_on_escape: true,
            on_dismiss: None,
            child: None,
        }
    }

    pub fn alignment(mut self, alignment: Alignment2D) -> Self {
        self.alignment = alignment;
        self
    }

    pub fn insets(mut self, insets: Insets) -> Result<Self, LayoutConfigError> {
        insets.validate()?;
        self.insets = insets;
        Ok(self)
    }

    pub fn max_width(mut self, max_width: f32) -> Self {
        self.max_width = Some(max_width);
        self
    }

    pub fn max_height(mut self, max_height: f32) -> Self {
        self.max_height = Some(max_height);
        self
    }

    pub fn barrier(mut self, enabled: bool) -> Self {
        self.barrier = enabled;
        self
    }

    pub fn barrier_color(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("ModalOverlay.barrier_color", color)?;
        self.barrier_color = color;
        Ok(self)
    }

    pub fn block_scroll(mut self, block: bool) -> Self {
        self.block_scroll = block;
        self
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

impl WithChildren for ModalOverlay {
    type Capability = SingleChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        children.into_single("ModalOverlay", &mut self.child)?;
        Ok(self)
    }
}

impl Component for ModalOverlay {
    fn build(&self, cx: &mut BuildCx) -> View {
        let Some(inner) = self.child.clone() else {
            return Portal::new().build(cx);
        };
        let mut constraints = ConstrainedBox::new();
        if let Some(max_width) = self.max_width {
            constraints = constraints.max_width(max_width);
        }
        if let Some(max_height) = self.max_height {
            constraints = constraints.max_height(max_height);
        }
        let inner = super::overlay_shell::wrap_escape_dismiss(
            inner,
            self.dismiss_on_escape,
            self.on_dismiss.clone(),
        );
        let scoped = crate::view! {
            FocusScope::new().modal(true) => {
                inner;
            }
        };
        let aligned = crate::view! {
            Align::new(self.alignment).insets(self.insets).expect("validated modal overlay insets") => {
                constraints => {
                    scoped;
                }
            }
        };
        super::overlay_shell::portal_overlay_shell(
            self.barrier,
            self.barrier_color,
            self.block_scroll,
            self.on_dismiss.clone(),
            aligned,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::event::{
        Key, KeyboardEvent, Modifiers, PointerButton, PointerEvent, PointerPhase, UiEvent,
    };
    use crate::layout::Point;
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::widgets::{Button, FocusHandle};
    use std::cell::Cell;
    use std::time::Instant;

    #[test]
    fn modal_overlay_traps_focus_and_dismisses_on_outside_click_or_escape() {
        let dismissed = Rc::new(Cell::new(0));
        let dm = dismissed.clone();
        let focus = FocusHandle::new();
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(400, 300, 1.0));
        runtime.set_root(move |_cx: &mut BuildCx| {
            let dm = dm.clone();
            crate::view! {
                ModalOverlay::new()
                    .max_width(200.0)
                    .on_dismiss(move || dm.set(dm.get() + 1)) => {
                    Button::text("Ok").focus_handle(focus);
                }
            }
        });
        runtime.request_focus(&focus);
        runtime.update(Instant::now());

        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(5.0, 5.0),
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        assert_eq!(dismissed.get(), 1);

        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
            Key::Escape,
            Modifiers::default(),
        )));
        assert_eq!(dismissed.get(), 2);
    }

    #[test]
    fn clicking_below_top_aligned_modal_overlay_reaches_barrier() {
        let dismissed = Rc::new(Cell::new(0));
        let dm = dismissed.clone();
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(400, 300, 1.0));
        runtime.set_root(move |_cx: &mut BuildCx| {
            let dm = dm.clone();
            crate::view! {
                ModalOverlay::new()
                    .alignment(Alignment2D::new(
                        crate::PositionAlignment::Center,
                        crate::PositionAlignment::Start,
                    ))
                    .max_width(200.0)
                    .on_dismiss(move || dm.set(dm.get() + 1)) => {
                    Button::text("Ok");
                }
            }
        });
        runtime.update(Instant::now());

        // Horizontally centered inside the max_width column, well below the button.
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(200.0, 200.0),
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        assert_eq!(dismissed.get(), 1);
    }
}
