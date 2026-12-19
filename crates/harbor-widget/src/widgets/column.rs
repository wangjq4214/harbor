use super::flex::{Axis, Flex, FlexOptions, MainAxisAlignment};
use crate::layout::{
    BoxConstraints, ChildMeasurer, CrossAxisAlignment, LayoutConfigError, LayoutError,
    ParentLayout, Point, Rect, Size,
};
use crate::scene::primitive::{Color, Primitive};
use crate::text::TextMetrics;
use crate::view::{AnyView, BuildCx, Component, View};

/// Vertical flex container. Stacks children top-to-bottom.
#[derive(Clone)]
pub struct Column {
    inner: Flex,
}

impl Default for Column {
    fn default() -> Self {
        Self::new()
    }
}

impl Column {
    pub fn new() -> Self {
        Column {
            inner: Flex::new(Axis::Vertical),
        }
    }

    pub fn with_options(options: FlexOptions) -> Result<Self, LayoutConfigError> {
        Ok(Self {
            inner: Flex::with_options(Axis::Vertical, options)?,
        })
    }

    pub fn get_options(&self) -> FlexOptions {
        self.inner.get_options()
    }

    pub fn cross_axis_alignment(mut self, alignment: CrossAxisAlignment) -> Self {
        self.inner = self.inner.cross_axis_alignment(alignment);
        self
    }

    /// Sets a finite, nonnegative minimum gap in logical pixels.
    pub fn gap(mut self, gap: f32) -> Result<Self, LayoutConfigError> {
        self.inner = self.inner.gap(gap)?;
        Ok(self)
    }

    /// Shrink to actual child heights, including loose flexible children.
    pub fn shrink_wrap(mut self, shrink_wrap: bool) -> Self {
        self.inner = self.inner.shrink_wrap(shrink_wrap);
        self
    }

    /// Wrap children onto new columns at the available height. See `Flex::wrap`.
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.inner = self.inner.wrap(wrap);
        self
    }

    pub fn main_axis_alignment(mut self, alignment: MainAxisAlignment) -> Self {
        self.inner = self.inner.main_axis_alignment(alignment);
        self
    }

    pub fn background(mut self, color: Color) -> Result<Self, crate::theme::ColorConfigError> {
        crate::theme::validate_color("Column.background", color)?;
        self.inner = self.inner.background(color)?;
        Ok(self)
    }

    /// Replaces the ordered child list, clearing it for empty input.
    pub fn children<T: crate::IntoChildView>(
        mut self,
        children: impl IntoIterator<Item = T>,
    ) -> Self {
        self.inner = self.inner.children(children);
        self
    }

    /// Appends children in iteration order.
    pub fn extend_children<T: crate::IntoChildView>(
        mut self,
        children: impl IntoIterator<Item = T>,
    ) -> Self {
        self.inner = self.inner.extend_children(children);
        self
    }

    /// Appends one child after all existing children.
    pub fn push_child(mut self, child: impl crate::IntoChildView) -> Self {
        self.inner = self.inner.push_child(child);
        self
    }
}

impl Component for Column {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::new(self.clone(), self.inner.children.clone(), None)
    }
}

impl crate::WithChildren for Column {
    type Capability = crate::MultiChild;
    fn with_children(
        mut self,
        children: crate::Children,
    ) -> Result<Self, crate::ChildConstructionError> {
        self.inner = self.inner.with_children(children)?;
        Ok(self)
    }
}

impl AnyView for Column {
    fn intrinsic_size(&self, constraints: BoxConstraints, metrics: &TextMetrics) -> Size {
        self.inner.intrinsic_size(constraints, metrics)
    }

    fn accepts_flex_children(&self) -> bool {
        self.inner.accepts_flex_children()
    }

    fn layout(
        &self,
        constraints: BoxConstraints,
        children: &mut dyn ChildMeasurer,
        metrics: &TextMetrics,
    ) -> Result<ParentLayout, LayoutError> {
        self.inner.layout(constraints, children, metrics)
    }

    fn layout_children(
        &self,
        constraints: BoxConstraints,
        child_sizes: &[Size],
        metrics: &TextMetrics,
    ) -> (Size, Vec<Point>) {
        self.inner
            .layout_children(constraints, child_sizes, metrics)
    }

    fn paint_primitives(&self, rect: Rect, metrics: &TextMetrics) -> Vec<Primitive> {
        self.inner.paint_primitives(rect, metrics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::sized_box::SizedBox;

    #[test]
    fn column_three_children() {
        let column = Column::new()
            .push_child(SizedBox::new(Size::new(50.0, 50.0)).unwrap())
            .push_child(SizedBox::new(Size::new(50.0, 50.0)).unwrap())
            .push_child(SizedBox::new(Size::new(50.0, 50.0)).unwrap());
        let constraints = BoxConstraints::loose(Size::new(800.0, 600.0));
        let child_sizes = vec![
            Size::new(50.0, 50.0),
            Size::new(50.0, 50.0),
            Size::new(50.0, 50.0),
        ];
        let (own, positions) = column.layout_children(
            constraints,
            &child_sizes,
            &crate::runtime::DEFAULT_TEXT_METRICS,
        );
        assert_eq!(own, Size::new(50.0, 150.0));
        assert_eq!(positions.len(), 3);
        assert_eq!(positions[0], Point::new(0.0, 0.0));
        assert_eq!(positions[1], Point::new(0.0, 50.0));
        assert_eq!(positions[2], Point::new(0.0, 100.0));
    }

    #[test]
    fn column_different_child_sizes() {
        let column = Column::new()
            .push_child(SizedBox::new(Size::new(50.0, 100.0)).unwrap())
            .push_child(SizedBox::new(Size::new(75.0, 200.0)).unwrap());
        let constraints = BoxConstraints::loose(Size::new(800.0, 600.0));
        let child_sizes = vec![Size::new(50.0, 100.0), Size::new(75.0, 200.0)];
        let (own, _positions) = column.layout_children(
            constraints,
            &child_sizes,
            &crate::runtime::DEFAULT_TEXT_METRICS,
        );
        assert_eq!(own, Size::new(75.0, 300.0));
    }

    #[test]
    fn column_cross_axis_center() {
        let column = Column::new()
            .cross_axis_alignment(CrossAxisAlignment::Center)
            .push_child(SizedBox::new(Size::new(20.0, 50.0)).unwrap())
            .push_child(SizedBox::new(Size::new(100.0, 50.0)).unwrap());
        let constraints = BoxConstraints::loose(Size::new(800.0, 600.0));
        let child_sizes = vec![Size::new(20.0, 50.0), Size::new(100.0, 50.0)];
        let (own, positions) = column.layout_children(
            constraints,
            &child_sizes,
            &crate::runtime::DEFAULT_TEXT_METRICS,
        );
        assert_eq!(own.width, 100.0);
        // First child (20 wide) centered in 100 width → x = 40
        assert_eq!(positions[0].x, 40.0);
        // Second child (100 wide) centered in 100 width → x = 0
        assert_eq!(positions[1].x, 0.0);
    }

    #[test]
    fn column_empty() {
        let column = Column::new();
        let constraints = BoxConstraints::loose(Size::new(800.0, 600.0));
        let (own, positions) =
            column.layout_children(constraints, &[], &crate::runtime::DEFAULT_TEXT_METRICS);
        assert_eq!(own, Size::ZERO);
        assert!(positions.is_empty());
    }

    #[test]
    fn column_child_taller_than_constraints() {
        let column = Column::new().push_child(SizedBox::new(Size::new(50.0, 1000.0)).unwrap());
        let constraints = BoxConstraints::tight(Size::new(500.0, 500.0));
        let child_sizes = vec![Size::new(50.0, 1000.0)];
        let (own, _positions) = column.layout_children(
            constraints,
            &child_sizes,
            &crate::runtime::DEFAULT_TEXT_METRICS,
        );
        // Both dimensions clamped to tight 500 (width 50 -> 500, height 1000 -> 500)
        assert_eq!(own, Size::new(500.0, 500.0));
    }

    #[test]
    fn column_cross_axis_end() {
        let column = Column::new()
            .cross_axis_alignment(CrossAxisAlignment::End)
            .push_child(SizedBox::new(Size::new(20.0, 50.0)).unwrap())
            .push_child(SizedBox::new(Size::new(100.0, 50.0)).unwrap());
        let constraints = BoxConstraints::loose(Size::new(800.0, 600.0));
        let child_sizes = vec![Size::new(20.0, 50.0), Size::new(100.0, 50.0)];
        let (own, positions) = column.layout_children(
            constraints,
            &child_sizes,
            &crate::runtime::DEFAULT_TEXT_METRICS,
        );
        assert_eq!(own.width, 100.0);
        // First child (20 wide) at end of 100 → x = 80
        assert_eq!(positions[0].x, 80.0);
        // Second child (100 wide) at end of 100 → x = 0
        assert_eq!(positions[1].x, 0.0);
    }

    #[test]
    fn column_background_paint() {
        let column = Column::new()
            .background(Color::BLUE)
            .expect("finite background");
        let rect = Rect::from_min_size(Point::ZERO, Size::new(200.0, 300.0));
        let prims = column.paint_primitives(rect, &crate::runtime::DEFAULT_TEXT_METRICS);
        assert_eq!(prims.len(), 1);
        match &prims[0] {
            Primitive::Quad {
                paint: crate::Paint::Solid(color),
                ..
            } => assert_eq!(*color, Color::BLUE),
            _ => panic!("expected Quad"),
        }
    }

    #[test]
    fn column_no_background_paint() {
        let column = Column::new();
        let rect = Rect::from_min_size(Point::ZERO, Size::new(200.0, 300.0));
        let prims = column.paint_primitives(rect, &crate::runtime::DEFAULT_TEXT_METRICS);
        assert!(prims.is_empty());
    }

    #[test]
    fn column_all_children_taller_than_max() {
        let column = Column::new()
            .push_child(SizedBox::new(Size::new(50.0, 400.0)).unwrap())
            .push_child(SizedBox::new(Size::new(50.0, 400.0)).unwrap());
        let constraints = BoxConstraints::tight(Size::new(500.0, 500.0));
        let child_sizes = vec![Size::new(50.0, 400.0), Size::new(50.0, 400.0)];
        let (own, _positions) = column.layout_children(
            constraints,
            &child_sizes,
            &crate::runtime::DEFAULT_TEXT_METRICS,
        );
        // Total height = 800, clamped to 500
        assert_eq!(own.height, 500.0);
    }

    #[test]
    fn column_cross_axis_stretch() {
        let column = Column::new()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .push_child(SizedBox::new(Size::new(20.0, 50.0)).unwrap())
            .push_child(SizedBox::new(Size::new(100.0, 50.0)).unwrap());
        let constraints = BoxConstraints::tight(Size::new(200.0, 200.0));
        let child_sizes = vec![Size::new(20.0, 50.0), Size::new(100.0, 50.0)];
        let (own, positions) = column.layout_children(
            constraints,
            &child_sizes,
            &crate::runtime::DEFAULT_TEXT_METRICS,
        );
        assert_eq!(own, Size::new(200.0, 200.0)); // clamped to tight
        // Stretch aligns at x=0 (offset is 0)
        assert_eq!(positions[0].x, 0.0);
        assert_eq!(positions[1].x, 0.0);
    }

    #[test]
    fn column_intrinsic_size() {
        let column = Column::new().push_child(SizedBox::new(Size::new(50.0, 50.0)).unwrap());
        let constraints = BoxConstraints::loose(Size::new(800.0, 600.0));
        let size = column.intrinsic_size(constraints, &crate::runtime::DEFAULT_TEXT_METRICS);
        // Column fills available max in loose mode
        assert_eq!(size, Size::new(800.0, 600.0));
    }
}
