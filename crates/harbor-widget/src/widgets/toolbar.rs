//! Generic horizontal `Toolbar`, `ToolbarSpacer`, and `ToolbarSeparator` widgets
//! styled via `Theme` / `ControlStyle`, plus shared segment splitting reused by `GlassToolbar`.

use crate::construction::{
    ChildConstructionError, Children, IntoChildView, Keyed, MultiChild, WithChildren,
};
use crate::decoration::{Border, BorderRadius, BoxDecoration};
use crate::layout::{CrossAxisAlignment, Insets, LayoutConfigError, Size};
use crate::paint::Paint;
use crate::scene::primitive::Color;
use crate::theme::{AppearanceError, ColorConfigError, ControlStyle};
use crate::view::{BuildCx, Component, View};
use crate::widgets::{DecoratedBox, Padding, Row, SizedBox, Spacer};
use std::any::TypeId;

/// Flexible spacer inside a [`Toolbar`] or [`GlassToolbar`](crate::widgets::GlassToolbar)
/// that splits adjacent controls into separate pill islands.
#[derive(Clone, Copy, Debug, Default)]
pub struct ToolbarSpacer;

impl ToolbarSpacer {
    pub const fn new() -> Self {
        Self
    }
}

impl Component for ToolbarSpacer {
    fn build(&self, cx: &mut BuildCx) -> View {
        Spacer::new().build(cx)
    }
}

/// Vertical divider inside a [`Toolbar`] styled with `cx.theme().divider.color`
/// unless overridden by `.color(...)`.
#[derive(Clone, Copy, Debug)]
pub struct ToolbarSeparator {
    height: f32,
    thickness: f32,
    color: Option<Color>,
}

impl Default for ToolbarSeparator {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolbarSeparator {
    pub const fn new() -> Self {
        Self {
            height: 22.0,
            thickness: 1.0,
            color: None,
        }
    }

    pub fn height(mut self, height: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("ToolbarSeparator.height", height)?;
        self.height = height.max(4.0);
        Ok(self)
    }

    pub fn thickness(mut self, thickness: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("ToolbarSeparator.thickness", thickness)?;
        self.thickness = thickness.max(1.0);
        Ok(self)
    }

    pub fn color(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("ToolbarSeparator.color", color)?;
        self.color = Some(color);
        Ok(self)
    }
}

impl Component for ToolbarSeparator {
    fn build(&self, cx: &mut BuildCx) -> View {
        let color = self.color.unwrap_or(cx.theme().divider.normal);
        Padding::new(Insets::symmetric(2.0, 0.0))
            .expect("valid separator padding")
            .child(
                SizedBox::new(Size::new(self.thickness, self.height))
                    .expect("valid separator size")
                    .background(color)
                    .expect("valid separator color"),
            )
            .build(cx)
    }
}

pub(crate) enum ToolbarChunk {
    Spacer,
    Segment(Vec<View>),
}

/// Checks whether a toolbar child is a [`ToolbarSpacer`] (keyed or unkeyed).
pub(crate) fn is_toolbar_spacer(view: &View) -> bool {
    let ty = view.widget_type();
    ty == TypeId::of::<ToolbarSpacer>() || ty == TypeId::of::<Keyed<ToolbarSpacer>>()
}

/// Splits toolbar children into contiguous non-empty segments separated by [`ToolbarSpacer`]s.
pub(crate) fn split_toolbar_segments(items: Vec<View>) -> Vec<ToolbarChunk> {
    let mut chunks = Vec::new();
    let mut current_segment = Vec::new();
    for item in items {
        if is_toolbar_spacer(&item) {
            if !current_segment.is_empty() {
                chunks.push(ToolbarChunk::Segment(std::mem::take(&mut current_segment)));
            }
            chunks.push(ToolbarChunk::Spacer);
        } else {
            current_segment.push(item);
        }
    }
    if !current_segment.is_empty() {
        chunks.push(ToolbarChunk::Segment(current_segment));
    }
    chunks
}

/// Horizontal toolbar container that splits items on [`ToolbarSpacer`] into
/// grouped surface islands styled with `Theme` / `ControlStyle`.
#[derive(Clone)]
pub struct Toolbar {
    items: Vec<View>,
    gap: f32,
    segment_gap: f32,
    padding: Insets,
    border_radius: BorderRadius,
    style: Option<ControlStyle>,
}

impl Default for Toolbar {
    fn default() -> Self {
        Self::new()
    }
}

impl Toolbar {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            gap: 8.0,
            segment_gap: 12.0,
            padding: Insets::symmetric(10.0, 6.0),
            border_radius: BorderRadius::all(22.0).expect("valid toolbar radius"),
            style: None,
        }
    }

    pub fn item(mut self, child: impl IntoChildView) -> Self {
        self.items.push(child.into_child_view());
        self
    }

    pub fn spacer(self) -> Self {
        self.item(ToolbarSpacer::new())
    }

    pub fn separator(self) -> Self {
        self.item(ToolbarSeparator::new())
    }

    pub fn children<T: IntoChildView>(mut self, items: impl IntoIterator<Item = T>) -> Self {
        self.items
            .extend(items.into_iter().map(IntoChildView::into_child_view));
        self
    }

    pub fn gap(mut self, gap: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("Toolbar.gap", gap)?;
        self.gap = gap;
        Ok(self)
    }

    pub fn segment_gap(mut self, gap: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("Toolbar.segment_gap", gap)?;
        self.segment_gap = gap;
        Ok(self)
    }

    pub fn padding(mut self, padding: Insets) -> Result<Self, LayoutConfigError> {
        padding.validate()?;
        self.padding = padding;
        Ok(self)
    }

    pub const fn border_radius(mut self, radius: BorderRadius) -> Self {
        self.border_radius = radius;
        self
    }

    pub fn style(mut self, style: ControlStyle) -> Result<Self, AppearanceError> {
        style.validate()?;
        self.style = Some(style);
        Ok(self)
    }
}

impl WithChildren for Toolbar {
    type Capability = MultiChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        self.items = children.into_views();
        Ok(self)
    }
}

impl Component for Toolbar {
    fn build(&self, cx: &mut BuildCx) -> View {
        let style = self
            .style
            .clone()
            .unwrap_or_else(|| cx.theme().button.clone());
        let deco = BoxDecoration::new()
            .try_paint(Paint::Solid(style.normal.background))
            .expect("valid toolbar fill")
            .border(
                Border::all(style.normal.border, style.border_width.max(1.0))
                    .expect("valid toolbar border"),
            )
            .border_radius(self.border_radius);

        let mut outer = Row::new()
            .gap(self.segment_gap)
            .expect("valid segment gap")
            .cross_axis_alignment(CrossAxisAlignment::Center);

        for chunk in split_toolbar_segments(self.items.clone()) {
            match chunk {
                ToolbarChunk::Spacer => {
                    outer = outer.push_child(Spacer::new());
                }
                ToolbarChunk::Segment(segment) => {
                    let row = Row::new()
                        .gap(self.gap)
                        .expect("valid toolbar gap")
                        .cross_axis_alignment(CrossAxisAlignment::Center)
                        .children(segment);
                    let padded = Padding::new(self.padding)
                        .expect("valid toolbar padding")
                        .child(row);
                    outer = outer.push_child(DecoratedBox::new(deco.clone()).child(padded));
                }
            }
        }

        outer.build(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::construction::ComponentExt as _;
    use crate::widgets::TextLabel;

    #[test]
    fn split_toolbar_segments_groups_around_spacers() {
        let items = vec![
            TextLabel::new("A").into_child_view(),
            ToolbarSpacer::new().into_child_view(),
            TextLabel::new("B").into_child_view(),
            ToolbarSpacer::new().keyed("mid").into_child_view(),
            TextLabel::new("C").into_child_view(),
        ];
        let chunks = split_toolbar_segments(items);
        assert_eq!(chunks.len(), 5);
        assert!(matches!(chunks[0], ToolbarChunk::Segment(ref v) if v.len() == 1));
        assert!(matches!(chunks[1], ToolbarChunk::Spacer));
        assert!(matches!(chunks[2], ToolbarChunk::Segment(ref v) if v.len() == 1));
        assert!(matches!(chunks[3], ToolbarChunk::Spacer));
        assert!(matches!(chunks[4], ToolbarChunk::Segment(ref v) if v.len() == 1));
    }

    #[test]
    fn toolbar_builders_validate_inputs() {
        assert!(Toolbar::new().gap(-1.0).is_err());
        assert!(Toolbar::new().segment_gap(f32::NAN).is_err());
        assert!(ToolbarSeparator::new().height(-2.0).is_err());
    }
}
