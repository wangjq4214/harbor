use crate::layout::{BoxConstraints, ChildMeasurer, LayoutError, ParentLayout, Point, Size};
use crate::text::TextMetrics;
use crate::view::{AnyView, BuildCx, Component, View};

/// Layout-transparent single-child wrapper that excludes itself and its entire
/// subtree from pointer hit-testing when `ignoring` is `true`.
///
/// Use this for decorative overlays (such as accent bars, badges, or drop
/// previews) painted above interactive siblings in a [`crate::widgets::Stack`].
#[derive(Clone)]
pub struct IgnorePointer {
    ignoring: bool,
    child: Option<View>,
}

impl IgnorePointer {
    /// Creates an `IgnorePointer` wrapper that ignores pointer events by default.
    pub fn new() -> Self {
        Self {
            ignoring: true,
            child: None,
        }
    }

    /// Controls whether this view and its descendants are excluded from hit-testing.
    pub fn ignoring(mut self, ignoring: bool) -> Self {
        self.ignoring = ignoring;
        self
    }

    /// Returns whether this wrapper currently excludes pointer events.
    pub fn is_ignoring(&self) -> bool {
        self.ignoring
    }

    /// Sets the transparently laid-out single child.
    pub fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }
}

impl Default for IgnorePointer {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for IgnorePointer {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::new(self.clone(), self.child.iter().cloned().collect(), None)
    }
}

impl crate::WithChildren for IgnorePointer {
    type Capability = crate::SingleChild;
    fn with_children(
        mut self,
        children: crate::Children,
    ) -> Result<Self, crate::ChildConstructionError> {
        children.into_single("IgnorePointer", &mut self.child)?;
        Ok(self)
    }
}

impl AnyView for IgnorePointer {
    fn ignores_pointer(&self) -> bool {
        self.ignoring
    }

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
}

#[cfg(test)]
mod tests {
    use super::IgnorePointer;
    use crate::input::event::{PointerButton, PointerEvent, PointerPhase, UiEvent};
    use crate::layout::{BoxConstraints, Point, Size};
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::view::{AnyView, BuildCx};
    use crate::widgets::{Button, SizedBox, Stack};
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Instant;

    fn click(rt: &mut Runtime, point: Point) {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            point,
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            point,
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )));
    }

    #[test]
    fn ignores_pointer_passes_clicks_through_interactive_subtree_to_sibling() {
        let behind = Rc::new(Cell::new(0));
        let overlay = Rc::new(Cell::new(0));
        let behind_cb = behind.clone();
        let overlay_cb = overlay.clone();

        let mut rt = Runtime::new();
        rt.set_viewport(Viewport::new(200, 100, 1.0));
        rt.set_root(move |_cx: &mut BuildCx| {
            let behind_cb = behind_cb.clone();
            let overlay_cb = overlay_cb.clone();
            crate::view! {
                Stack::new() => {
                    Button::text("Behind").on_click(move |_| behind_cb.set(behind_cb.get() + 1));
                    IgnorePointer::new() => {
                        Button::text("Overlay").on_click(move |_| overlay_cb.set(overlay_cb.get() + 1));
                    }
                }
            }
        });
        rt.update(Instant::now());

        click(&mut rt, Point::new(20.0, 16.0));
        assert_eq!(behind.get(), 1);
        assert_eq!(overlay.get(), 0);
    }

    #[test]
    fn ignoring_false_restores_child_hit_testing() {
        let behind = Rc::new(Cell::new(0));
        let overlay = Rc::new(Cell::new(0));
        let behind_cb = behind.clone();
        let overlay_cb = overlay.clone();

        let mut rt = Runtime::new();
        rt.set_viewport(Viewport::new(200, 100, 1.0));
        rt.set_root(move |_cx: &mut BuildCx| {
            let behind_cb = behind_cb.clone();
            let overlay_cb = overlay_cb.clone();
            crate::view! {
                Stack::new() => {
                    Button::text("Behind").on_click(move |_| behind_cb.set(behind_cb.get() + 1));
                    IgnorePointer::new().ignoring(false) => {
                        Button::text("Overlay").on_click(move |_| overlay_cb.set(overlay_cb.get() + 1));
                    }
                }
            }
        });
        rt.update(Instant::now());

        click(&mut rt, Point::new(20.0, 16.0));
        assert_eq!(behind.get(), 0);
        assert_eq!(overlay.get(), 1);
    }

    #[test]
    fn layout_preserves_child_size_and_origin() {
        struct SingleMeasurer(Size);
        impl crate::layout::ChildMeasurer for SingleMeasurer {
            fn len(&self) -> usize {
                1
            }
            fn measure(
                &mut self,
                _index: usize,
                _constraints: BoxConstraints,
            ) -> Result<Size, crate::layout::LayoutError> {
                Ok(self.0)
            }
            fn parent_data(
                &self,
                _index: usize,
            ) -> Result<crate::layout::ParentData, crate::layout::LayoutError> {
                Ok(crate::layout::ParentData::default())
            }
        }

        let wrapper = IgnorePointer::new().child(SizedBox::new(Size::new(32.0, 14.0)).unwrap());
        let mut measurer = SingleMeasurer(Size::new(32.0, 14.0));
        let layout = wrapper
            .layout(
                BoxConstraints::loose(Size::new(100.0, 100.0)),
                &mut measurer,
                &crate::runtime::DEFAULT_TEXT_METRICS,
            )
            .expect("valid layout");
        assert_eq!(layout.size, Size::new(32.0, 14.0));
        assert_eq!(layout.placements, vec![(0, Point::ZERO)]);
    }
}
