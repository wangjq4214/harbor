use crate::input::event::UiEvent;
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{BoxConstraints, Point, Rect, Size};
use crate::text::TextMetrics;
use crate::view::{AnyView, BuildCx, Component, View};

/// A container that manages Tab/Shift+Tab focus traversal within its subtree.
///
/// When `modal` is true, events targeting widgets outside this scope are
/// blocked during the capture phase.
#[derive(Clone)]
pub struct FocusScope {
    pub modal: bool,
    child: Option<View>,
}

impl Default for FocusScope {
    fn default() -> Self {
        Self::new()
    }
}

impl FocusScope {
    pub fn new() -> Self {
        FocusScope {
            modal: false,
            child: None,
        }
    }

    pub fn modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    /// Replaces the optional child slot.
    pub fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }
}

impl Component for FocusScope {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::new(self.clone(), self.child.iter().cloned().collect(), None)
    }
}

impl crate::WithChildren for FocusScope {
    type Capability = crate::SingleChild;
    fn with_children(
        mut self,
        children: crate::Children,
    ) -> Result<Self, crate::ChildConstructionError> {
        children.into_single("FocusScope", &mut self.child)?;
        Ok(self)
    }
}

impl AnyView for FocusScope {
    fn intrinsic_size(&self, constraints: BoxConstraints, _metrics: &TextMetrics) -> Size {
        constraints.constrain(Size::ZERO)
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

    fn handle_event(&self, _event: &UiEvent, _ctx: &mut EventCtx, _rect: Rect) -> EventHandled {
        EventHandled::Ignored
    }

    fn is_modal_scope(&self) -> bool {
        self.modal
    }

    fn is_focus_scope(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::input::event::Modifiers;

    use super::*;

    #[test]
    fn should_use_finite_child_extent_under_unbounded_constraints() {
        let scope = FocusScope::new();
        let metrics = &crate::runtime::DEFAULT_TEXT_METRICS;
        let constraints = BoxConstraints {
            min: Size::new(10.0, 40.0),
            max: Size::new(f32::INFINITY, f32::INFINITY),
        };
        let (size, origins) = scope.layout_children(constraints, &[Size::new(30.0, 60.0)], metrics);
        assert_eq!(size, Size::new(30.0, 60.0));
        assert_eq!(origins, vec![Point::ZERO; 1]);
        assert_eq!(
            scope.layout_children(constraints, &[], metrics).0,
            constraints.min
        );
        let with_child = scope.child(crate::widgets::sized_box::SizedBox::new(Size::ZERO).unwrap());
        assert_eq!(
            with_child.intrinsic_size(constraints, metrics),
            constraints.min
        );
    }

    #[test]
    fn focus_scope_not_modal_by_default() {
        let scope = FocusScope::new();
        assert!(!scope.is_modal_scope());
    }

    #[test]
    fn focus_scope_modal_flag() {
        let scope = FocusScope::new().modal(true);
        assert!(scope.is_modal_scope());
    }

    #[test]
    fn focus_scope_build() {
        let scope = FocusScope::new().modal(true);
        let mut cx = BuildCx::stub();
        let view = scope.build(&mut cx);
        // Verify the view can be decomposed
        let (inner, children, _key) = view.decompose();
        assert!(children.is_empty());
        assert!(inner.is_modal_scope());
    }

    #[test]
    fn focus_scope_is_declarative_and_ignores_direct_events() {
        use crate::input::event::{Key, KeyboardEvent};
        let scope = FocusScope::new();
        let rect = Rect::from_min_size(Point::ZERO, Size::new(100.0, 100.0));
        for key in [Key::Tab, Key::Enter] {
            let event = UiEvent::Keyboard(KeyboardEvent::key_down(key, Modifiers::default()));
            let mut ctx = EventCtx::new();
            assert_eq!(
                scope.handle_event(&event, &mut ctx, rect),
                EventHandled::Ignored
            );
            assert!(ctx.take_commands().is_empty());
        }
    }

    #[test]
    fn runtime_dispatches_tab_and_shift_tab_within_focus_scope() {
        use crate::construction::IntoChildView as _;
        use crate::input::event::{Key, KeyboardEvent};
        use crate::runtime::Runtime;
        use crate::widgets::{Column, InteractiveRegion};

        #[derive(Clone)]
        struct Probe;

        impl Component for Probe {
            fn build(&self, _cx: &mut BuildCx) -> View {
                let btn1 = InteractiveRegion::new().focusable(true);
                let btn2 = InteractiveRegion::new().focusable(true);
                FocusScope::new()
                    .child(Column::new().push_child(btn1).push_child(btn2))
                    .into_child_view()
            }
        }

        let mut runtime = Runtime::new();
        runtime.set_root(Probe);
        let _ = runtime.update(std::time::Instant::now());

        let tab = UiEvent::Keyboard(KeyboardEvent::key_down(Key::Tab, Modifiers::default()));
        let shift_tab = UiEvent::Keyboard(KeyboardEvent::key_down(
            Key::Tab,
            Modifiers {
                shift: true,
                ..Default::default()
            },
        ));

        assert!(runtime.dispatch(tab.clone()).request_redraw);
        let first = runtime.input().focused;
        assert!(first.is_some());

        assert!(runtime.dispatch(tab).request_redraw);
        let second = runtime.input().focused;
        assert!(second.is_some());
        assert_ne!(second, first);

        assert!(runtime.dispatch(shift_tab).request_redraw);
        assert_eq!(runtime.input().focused, first);
    }

    #[test]
    fn focus_scope_intrinsic_size_with_child() {
        use crate::widgets::sized_box::SizedBox;
        let scope = FocusScope::new().child(SizedBox::new(Size::new(100.0, 50.0)).unwrap());
        let constraints = BoxConstraints::loose(Size::new(800.0, 600.0));
        let size = scope.intrinsic_size(constraints, &crate::runtime::DEFAULT_TEXT_METRICS);
        // FocusScope is layout-transparent and does not greedily fill bounded space.
        assert_eq!(size, Size::ZERO);
    }

    #[test]
    fn focus_scope_intrinsic_size_without_child() {
        let scope = FocusScope::new();
        let constraints = BoxConstraints::loose(Size::new(800.0, 600.0));
        let size = scope.intrinsic_size(constraints, &crate::runtime::DEFAULT_TEXT_METRICS);
        // Without a child, FocusScope reports zero
        assert_eq!(size, Size::ZERO);
    }

    #[test]
    fn focus_scope_layout_children_with_child() {
        let scope = FocusScope::new();
        let constraints = BoxConstraints::loose(Size::new(800.0, 600.0));
        let child_sizes = vec![Size::new(100.0, 50.0)];
        let (own, positions) = scope.layout_children(
            constraints,
            &child_sizes,
            &crate::runtime::DEFAULT_TEXT_METRICS,
        );
        assert_eq!(own, Size::new(100.0, 50.0));
        assert_eq!(positions.len(), 1);
        assert_eq!(positions[0], Point::ZERO);
    }

    #[test]
    fn focus_scope_layout_children_empty() {
        let scope = FocusScope::new();
        let constraints = BoxConstraints::loose(Size::new(800.0, 600.0));
        let (own, positions) =
            scope.layout_children(constraints, &[], &crate::runtime::DEFAULT_TEXT_METRICS);
        assert_eq!(own, Size::ZERO);
        assert!(positions.is_empty());
    }

    #[test]
    fn focus_scope_in_column_does_not_starve_expanded_sibling() {
        use crate::ComponentExt as _;
        use crate::layout::CrossAxisAlignment;
        use crate::renderer::Viewport;
        use crate::runtime::Runtime;
        use crate::widgets::{Column, Expanded, Portal, SizedBox};

        for modal in [false, true] {
            let mut runtime = Runtime::new();
            runtime.set_viewport(Viewport::new(400, 300, 1.0));
            runtime.set_root(move |_cx: &mut BuildCx| {
                crate::view! {
                    Column::new().cross_axis_alignment(CrossAxisAlignment::Stretch) => {
                        Expanded::new().keyed("main") => {
                            SizedBox::new(Size::ZERO).expect("zero size");
                        }
                        FocusScope::new().modal(modal).keyed("portal-scope") => {
                            Portal::new() => {
                                SizedBox::new(Size::new(120.0, 80.0)).expect("popup size");
                            }
                        }
                        FocusScope::new().modal(modal).keyed("inline-scope") => {
                            SizedBox::new(Size::new(100.0, 40.0)).expect("inline size");
                        }
                    }
                }
            });
            runtime.update(std::time::Instant::now());

            let mut pending = vec![runtime.root_id().unwrap()];
            let mut main_rect = None;
            let mut portal_scope_rect = None;
            let mut inline_scope_rect = None;
            while let Some(id) = pending.pop() {
                let fiber = runtime.arena().get(id).unwrap();
                pending.extend_from_slice(fiber.children());
                match fiber.key().map(|k| k.text()) {
                    Some("main") => main_rect = fiber.layout_rect(),
                    Some("portal-scope") => portal_scope_rect = fiber.layout_rect(),
                    Some("inline-scope") => inline_scope_rect = fiber.layout_rect(),
                    _ => {}
                }
            }
            assert_eq!(
                portal_scope_rect.map(|r| r.size()),
                Some(Size::new(400.0, 0.0)),
                "modal={modal}: FocusScope wrapping only a Portal must collapse to 0 height"
            );
            assert_eq!(
                inline_scope_rect.map(|r| r.size()),
                Some(Size::new(400.0, 40.0)),
                "modal={modal}: FocusScope wrapping an inline child must match child height"
            );
            assert_eq!(
                main_rect.map(|r| r.size()),
                Some(Size::new(400.0, 260.0)),
                "modal={modal}: Expanded sibling must keep all remaining height"
            );
        }
    }
}
