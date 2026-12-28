use crate::layout::{BoxConstraints, Point, Rect, Size};
use crate::scene::primitive::{Color, Primitive};
use crate::text::TextMetrics;
use crate::view::{AnyView, BuildCx, Component, View};

/// Overlay container. Positions all children at the same origin (0,0).
#[derive(Clone)]
pub struct Stack {
    background: Option<Color>,
    children: Vec<View>,
}

impl Default for Stack {
    fn default() -> Self {
        Self::new()
    }
}

impl Stack {
    pub fn new() -> Self {
        Stack {
            background: None,
            children: vec![],
        }
    }

    pub fn background(mut self, color: Color) -> Result<Self, crate::theme::ColorConfigError> {
        crate::theme::validate_color("Stack.background", color)?;
        self.background = Some(color);
        Ok(self)
    }

    /// Replaces the ordered child list, clearing it for empty input.
    pub fn children<T: crate::IntoChildView>(
        mut self,
        children: impl IntoIterator<Item = T>,
    ) -> Self {
        self.children = children
            .into_iter()
            .map(crate::IntoChildView::into_child_view)
            .collect();
        self
    }

    /// Appends children in iteration order.
    pub fn extend_children<T: crate::IntoChildView>(
        mut self,
        children: impl IntoIterator<Item = T>,
    ) -> Self {
        self.children.extend(
            children
                .into_iter()
                .map(crate::IntoChildView::into_child_view),
        );
        self
    }

    /// Appends one child after all existing children.
    pub fn push_child(mut self, child: impl crate::IntoChildView) -> Self {
        self.children.push(child.into_child_view());
        self
    }
}

impl Component for Stack {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::new(self.clone(), self.children.clone(), None)
    }
}

impl crate::WithChildren for Stack {
    type Capability = crate::MultiChild;
    fn with_children(
        mut self,
        children: crate::Children,
    ) -> Result<Self, crate::ChildConstructionError> {
        self.children = children.into_views();
        Ok(self)
    }
}

impl AnyView for Stack {
    fn layout_children(
        &self,
        constraints: BoxConstraints,
        child_sizes: &[Size],
        _metrics: &TextMetrics,
    ) -> (Size, Vec<Point>) {
        let max_width = child_sizes.iter().map(|s| s.width).fold(0.0, f32::max);
        let max_height = child_sizes.iter().map(|s| s.height).fold(0.0, f32::max);
        let own = constraints.constrain(Size::new(max_width, max_height));
        let positions = vec![Point::ZERO; child_sizes.len()];
        (own, positions)
    }

    fn paint_primitives(&self, rect: Rect, _metrics: &TextMetrics) -> Vec<Primitive> {
        self.background
            .map(|c| Primitive::quad(rect, c, 0.0))
            .into_iter()
            .collect()
    }
}

/// Layout-compact overlay positioner that passes **loose** constraints to its child
/// (preventing tight `Stack` parents from stretching floating pills/knobs/menus) while
/// reporting only the child's offset footprint.
#[derive(Clone)]
pub(crate) struct LoosePosition {
    offset: Point,
    child: Option<View>,
}

impl LoosePosition {
    pub(crate) const fn new(offset: Point) -> Self {
        Self {
            offset,
            child: None,
        }
    }

    pub(crate) fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }
}

impl Component for LoosePosition {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::new(self.clone(), self.child.iter().cloned().collect(), None)
    }
}

impl AnyView for LoosePosition {
    fn hit_test(&self, _: Point, _: Rect) -> bool {
        false
    }

    fn child_constraints(&self, constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::loose(constraints.max)
    }

    fn layout_children(
        &self,
        constraints: BoxConstraints,
        children: &[Size],
        _: &TextMetrics,
    ) -> (Size, Vec<Point>) {
        let child = children.first().copied().unwrap_or(Size::ZERO);
        let x = self.offset.x.max(0.0);
        let y = self.offset.y.max(0.0);
        let size = constraints.constrain(Size::new(x + child.width, y + child.height));
        (size, vec![Point::new(x, y); children.len()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::sized_box::SizedBox;

    #[test]
    fn stack_two_children() {
        let stack = Stack::new()
            .push_child(SizedBox::new(Size::new(100.0, 50.0)).unwrap())
            .push_child(SizedBox::new(Size::new(80.0, 40.0)).unwrap());
        let constraints = BoxConstraints::loose(Size::new(800.0, 600.0));
        let child_sizes = vec![Size::new(100.0, 50.0), Size::new(80.0, 40.0)];
        let (own, positions) = stack.layout_children(
            constraints,
            &child_sizes,
            &crate::runtime::DEFAULT_TEXT_METRICS,
        );
        assert_eq!(own, Size::new(100.0, 50.0));
        assert_eq!(positions.len(), 2);
        assert_eq!(positions[0], Point::ZERO);
        assert_eq!(positions[1], Point::ZERO);
    }

    #[test]
    fn stack_empty() {
        let stack = Stack::new();
        let constraints = BoxConstraints::loose(Size::new(800.0, 600.0));
        let (own, positions) =
            stack.layout_children(constraints, &[], &crate::runtime::DEFAULT_TEXT_METRICS);
        assert_eq!(own, Size::ZERO);
        assert!(positions.is_empty());
    }

    #[test]
    fn stack_background_paint() {
        let stack = Stack::new()
            .background(Color::GREEN)
            .expect("finite background");
        let rect = Rect::from_min_size(Point::ZERO, Size::new(200.0, 100.0));
        let prims = stack.paint_primitives(rect, &crate::runtime::DEFAULT_TEXT_METRICS);
        assert_eq!(prims.len(), 1);
        match &prims[0] {
            Primitive::Quad {
                paint: crate::Paint::Solid(color),
                ..
            } => assert_eq!(*color, Color::GREEN),
            _ => panic!("expected Quad"),
        }
    }

    #[test]
    fn stack_no_background_paint() {
        let stack = Stack::new();
        let rect = Rect::from_min_size(Point::ZERO, Size::new(200.0, 100.0));
        let prims = stack.paint_primitives(rect, &crate::runtime::DEFAULT_TEXT_METRICS);
        assert!(prims.is_empty());
    }

    #[test]
    fn stack_child_larger_than_constraints() {
        let stack = Stack::new().push_child(SizedBox::new(Size::new(1000.0, 1000.0)).unwrap());
        let constraints = BoxConstraints::tight(Size::new(500.0, 500.0));
        let child_sizes = vec![Size::new(1000.0, 1000.0)];
        let (own, positions) = stack.layout_children(
            constraints,
            &child_sizes,
            &crate::runtime::DEFAULT_TEXT_METRICS,
        );
        assert_eq!(own, Size::new(500.0, 500.0));
        assert_eq!(positions[0], Point::ZERO);
    }

    #[test]
    fn stack_three_children_all_at_origin() {
        let stack = Stack::new()
            .push_child(SizedBox::new(Size::new(100.0, 100.0)).unwrap())
            .push_child(SizedBox::new(Size::new(80.0, 80.0)).unwrap())
            .push_child(SizedBox::new(Size::new(60.0, 60.0)).unwrap());
        let constraints = BoxConstraints::loose(Size::new(800.0, 600.0));
        let child_sizes = vec![
            Size::new(100.0, 100.0),
            Size::new(80.0, 80.0),
            Size::new(60.0, 60.0),
        ];
        let (own, positions) = stack.layout_children(
            constraints,
            &child_sizes,
            &crate::runtime::DEFAULT_TEXT_METRICS,
        );
        assert_eq!(own, Size::new(100.0, 100.0)); // max child size
        assert_eq!(positions.len(), 3);
        // All at origin
        for pos in &positions {
            assert_eq!(*pos, Point::ZERO);
        }
    }
}
