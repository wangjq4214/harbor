use crate::{
    BorderRadius, GlassStyle, GlassToneMode,
    glass::GlassSpec,
    layout::{BoxConstraints, Point, Rect, Size},
    scene::primitive::Primitive,
    text::TextMetrics,
    view::{AnyView, BuildCx, Component, View},
};

/// Locally renders a native iOS 27 Liquid Glass surface backed by the shared Mipmap
/// blur pyramid; its child stays sharp.
///
/// Visual outset (drop shadow and outward hairline) never alters layout size or
/// hit-testing. Use [`crate::runtime::Runtime::encode_frame`] to render scenes
/// with glass filters.
#[derive(Clone)]
pub struct BackdropFilter {
    radius: BorderRadius,
    spec: GlassSpec,
    enabled: bool,
    child: Option<View>,
}

impl BackdropFilter {
    /// Constructs a native iOS 27 Liquid Glass filter backed by the shared Mipmap blur pyramid.
    ///
    /// Visual outset (drop shadow and outward hairline) never alters layout size or hit-testing.
    pub fn glass(style: GlassStyle) -> Self {
        Self {
            radius: BorderRadius::default(),
            spec: style.to_spec(),
            enabled: style.enabled,
            child: None,
        }
    }

    /// Internal constructor preserving custom optical specs (glow, lens capture, recipe overrides).
    pub(crate) fn from_spec(spec: GlassSpec) -> Self {
        Self {
            radius: BorderRadius::default(),
            spec,
            enabled: true,
            child: None,
        }
    }

    /// The filter's shape, independent of child decoration and clipping.
    pub fn border_radius(mut self, radius: BorderRadius) -> Self {
        self.radius = radius;
        self
    }

    pub fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }
}

impl Component for BackdropFilter {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::new(self.clone(), self.child.iter().cloned().collect(), None)
    }
}

impl crate::WithChildren for BackdropFilter {
    type Capability = crate::SingleChild;
    fn with_children(
        mut self,
        children: crate::Children,
    ) -> Result<Self, crate::ChildConstructionError> {
        children.into_single("BackdropFilter", &mut self.child)?;
        Ok(self)
    }
}

impl AnyView for BackdropFilter {
    fn layout_children(
        &self,
        constraints: BoxConstraints,
        children: &[Size],
        _: &TextMetrics,
    ) -> (Size, Vec<Point>) {
        (
            constraints.constrain(children.first().copied().unwrap_or(Size::ZERO)),
            vec![Point::ZERO; children.len()],
        )
    }

    fn hit_test(&self, _: Point, _: Rect) -> bool {
        false
    }

    fn glass_appearance(&self) -> Option<(GlassToneMode, bool)> {
        self.enabled.then_some((
            GlassToneMode::from_appearance(self.spec.appearance),
            self.spec.dark,
        ))
    }

    fn paint_primitives(&self, rect: Rect, _: &TextMetrics) -> Vec<Primitive> {
        if !self.enabled || rect.size().width <= 0.0 || rect.size().height <= 0.0 {
            return Vec::new();
        }
        let Ok(radius) = self.radius.normalize(rect.size()) else {
            return Vec::new();
        };
        vec![Primitive::glass(rect, radius.as_array(), self.spec)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::DEFAULT_TEXT_METRICS;

    #[test]
    fn glass_filter_is_layout_and_hit_test_neutral_despite_visual_outset() {
        let style = GlassStyle::regular().dark(true);
        let filter = BackdropFilter::glass(style).border_radius(BorderRadius::all(16.0).unwrap());
        let size = Size::new(120.0, 64.0);
        let rect = Rect::from_min_size(Point::new(20.0, 20.0), size);
        assert_eq!(
            filter.layout_children(BoxConstraints::loose(size), &[size], &DEFAULT_TEXT_METRICS),
            (size, vec![Point::ZERO])
        );
        assert!(!filter.hit_test(Point::new(30.0, 30.0), rect));
        assert!(!filter.hit_test(Point::new(15.0, 15.0), rect));
        let prims = filter.paint_primitives(rect, &DEFAULT_TEXT_METRICS);
        assert_eq!(prims.len(), 1);
        assert!(matches!(
            prims[0],
            Primitive::Glass {
                rect: r,
                spec,
                ..
            } if r == rect && spec == style
        ));
    }
}
