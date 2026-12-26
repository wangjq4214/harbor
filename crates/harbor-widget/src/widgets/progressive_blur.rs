//! Directional 5-band smooth progressive blur widget sampling the shared Mipmap pyramid.
//!
//! 5-band smoothstep progressive blur weights adapted from Glass-HQ/liquid-glass (`frost.frag`, MIT).
//! Copyright (c) 2026 Glass HQ.

use crate::{
    BorderRadius, DecorationError,
    glass::DEFAULT_PROGRESSIVE_BLUR_RADIUS,
    layout::{BoxConstraints, Point, Rect, Size},
    scene::primitive::Primitive,
    text::TextMetrics,
    view::{AnyView, BuildCx, Component, PaintPhase, View},
};

/// Maximum configurable edge band distance in logical dp.
pub const MAX_PROGRESSIVE_EDGE_DP: f32 = 512.0;

/// Maximum peak blur radius in logical dp at the outer edge.
pub const MAX_PROGRESSIVE_BLUR_DP: f32 = 64.0;

/// Applies a 5-band directional progressive blur over configured edge bands
/// (`top`, `right`, `bottom`, `left`) of its child while leaving interior content sharp.
///
/// Paints in [`PaintPhase::AfterChildren`] so scrolled child content (such as a
/// [`crate::ScrollView`]) blurs smoothly as it passes beneath the configured edges.
/// Layout- and hit-test-neutral [`crate::SingleChild`] wrapper.
#[derive(Clone)]
pub struct ProgressiveBlur {
    edges: [f32; 4], // top, right, bottom, left
    max_blur: f32,
    radius: BorderRadius,
    child: Option<View>,
}

impl Default for ProgressiveBlur {
    fn default() -> Self {
        Self::new()
    }
}

fn validate_edge(field: &'static str, value: f32) -> Result<f32, DecorationError> {
    if !value.is_finite() {
        return Err(DecorationError::NonFinite { field });
    }
    if value < 0.0 {
        return Err(DecorationError::Negative { field });
    }
    Ok(value.min(MAX_PROGRESSIVE_EDGE_DP))
}

impl ProgressiveBlur {
    /// Creates a `ProgressiveBlur` with all edge bands disabled (`0.0`) and default `max_blur`.
    pub fn new() -> Self {
        Self {
            edges: [0.0; 4],
            max_blur: DEFAULT_PROGRESSIVE_BLUR_RADIUS,
            radius: BorderRadius::default(),
            child: None,
        }
    }

    /// Creates a `ProgressiveBlur` with explicit `(top, right, bottom, left)` edge distances (dp).
    pub fn trbl(top: f32, right: f32, bottom: f32, left: f32) -> Result<Self, DecorationError> {
        Ok(Self {
            edges: [
                validate_edge("progressive_blur.top", top)?,
                validate_edge("progressive_blur.right", right)?,
                validate_edge("progressive_blur.bottom", bottom)?,
                validate_edge("progressive_blur.left", left)?,
            ],
            max_blur: DEFAULT_PROGRESSIVE_BLUR_RADIUS,
            radius: BorderRadius::default(),
            child: None,
        })
    }

    /// Creates a `ProgressiveBlur` with vertical `(top, bottom)` edge bands (dp).
    pub fn vertical(top: f32, bottom: f32) -> Result<Self, DecorationError> {
        Self::trbl(top, 0.0, bottom, 0.0)
    }

    /// Creates a `ProgressiveBlur` with horizontal `(left, right)` edge bands (dp).
    pub fn horizontal(left: f32, right: f32) -> Result<Self, DecorationError> {
        Self::trbl(0.0, right, 0.0, left)
    }

    pub fn top(mut self, distance: f32) -> Result<Self, DecorationError> {
        self.edges[0] = validate_edge("progressive_blur.top", distance)?;
        Ok(self)
    }

    pub fn right(mut self, distance: f32) -> Result<Self, DecorationError> {
        self.edges[1] = validate_edge("progressive_blur.right", distance)?;
        Ok(self)
    }

    pub fn bottom(mut self, distance: f32) -> Result<Self, DecorationError> {
        self.edges[2] = validate_edge("progressive_blur.bottom", distance)?;
        Ok(self)
    }

    pub fn left(mut self, distance: f32) -> Result<Self, DecorationError> {
        self.edges[3] = validate_edge("progressive_blur.left", distance)?;
        Ok(self)
    }

    /// Sets the peak blur radius (in logical dp, `>= 0`, finite, capped at 64 dp) at the outer edge.
    pub fn max_blur(mut self, blur: f32) -> Result<Self, DecorationError> {
        if !blur.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "progressive_blur.max_blur",
            });
        }
        if blur < 0.0 {
            return Err(DecorationError::Negative {
                field: "progressive_blur.max_blur",
            });
        }
        self.max_blur = blur.min(MAX_PROGRESSIVE_BLUR_DP);
        Ok(self)
    }

    /// Optional rounded corner mask matching an enclosing container.
    pub fn border_radius(mut self, radius: BorderRadius) -> Self {
        self.radius = radius;
        self
    }

    pub fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }

    /// Configured `(top, right, bottom, left)` edge band distances in logical dp.
    pub const fn edges(&self) -> [f32; 4] {
        self.edges
    }

    /// Configured peak blur radius in logical dp.
    pub const fn max_blur_radius(&self) -> f32 {
        self.max_blur
    }
}

impl Component for ProgressiveBlur {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::new(self.clone(), self.child.iter().cloned().collect(), None)
    }
}

impl crate::WithChildren for ProgressiveBlur {
    type Capability = crate::SingleChild;
    fn with_children(
        mut self,
        children: crate::Children,
    ) -> Result<Self, crate::ChildConstructionError> {
        children.into_single("ProgressiveBlur", &mut self.child)?;
        Ok(self)
    }
}

impl AnyView for ProgressiveBlur {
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

    fn paint_primitives_for_phase(
        &self,
        phase: PaintPhase,
        rect: Rect,
        _: &TextMetrics,
    ) -> Vec<Primitive> {
        if phase != PaintPhase::AfterChildren {
            return Vec::new();
        }
        if rect.size().width <= 0.0
            || rect.size().height <= 0.0
            || self.max_blur <= 0.0
            || self.edges.iter().all(|&e| e <= 0.0)
        {
            return Vec::new();
        }
        let Ok(radius) = self.radius.normalize(rect.size()) else {
            return Vec::new();
        };
        vec![Primitive::progressive_blur(
            rect,
            radius.as_array(),
            self.edges,
            self.max_blur,
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::DEFAULT_TEXT_METRICS;

    #[test]
    fn validates_edges_and_max_blur_without_altering_layout_or_hit_testing() {
        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(
                ProgressiveBlur::new().top(invalid).err(),
                Some(DecorationError::NonFinite {
                    field: "progressive_blur.top"
                })
            );
            assert_eq!(
                ProgressiveBlur::new().right(invalid).err(),
                Some(DecorationError::NonFinite {
                    field: "progressive_blur.right"
                })
            );
            assert_eq!(
                ProgressiveBlur::new().bottom(invalid).err(),
                Some(DecorationError::NonFinite {
                    field: "progressive_blur.bottom"
                })
            );
            assert_eq!(
                ProgressiveBlur::new().left(invalid).err(),
                Some(DecorationError::NonFinite {
                    field: "progressive_blur.left"
                })
            );
            assert_eq!(
                ProgressiveBlur::new().max_blur(invalid).err(),
                Some(DecorationError::NonFinite {
                    field: "progressive_blur.max_blur"
                })
            );
        }
        assert_eq!(
            ProgressiveBlur::trbl(-1.0, 0.0, 0.0, 0.0).err(),
            Some(DecorationError::Negative {
                field: "progressive_blur.top"
            })
        );
        assert_eq!(
            ProgressiveBlur::trbl(0.0, -1.0, 0.0, 0.0).err(),
            Some(DecorationError::Negative {
                field: "progressive_blur.right"
            })
        );
        assert_eq!(
            ProgressiveBlur::trbl(0.0, 0.0, -1.0, 0.0).err(),
            Some(DecorationError::Negative {
                field: "progressive_blur.bottom"
            })
        );
        assert_eq!(
            ProgressiveBlur::trbl(0.0, 0.0, 0.0, -1.0).err(),
            Some(DecorationError::Negative {
                field: "progressive_blur.left"
            })
        );
        assert_eq!(
            ProgressiveBlur::new().max_blur(-2.0).err(),
            Some(DecorationError::Negative {
                field: "progressive_blur.max_blur"
            })
        );

        let blur = ProgressiveBlur::trbl(f32::MAX, 12.0, 24.0, 8.0)
            .unwrap()
            .max_blur(f32::MAX)
            .unwrap();
        assert_eq!(blur.edges(), [MAX_PROGRESSIVE_EDGE_DP, 12.0, 24.0, 8.0]);
        assert_eq!(blur.max_blur_radius(), MAX_PROGRESSIVE_BLUR_DP);

        let size = Size::new(200.0, 120.0);
        let rect = Rect::from_min_size(Point::new(5.0, 5.0), size);
        assert_eq!(
            blur.layout_children(BoxConstraints::loose(size), &[size], &DEFAULT_TEXT_METRICS),
            (size, vec![Point::ZERO])
        );
        assert!(!blur.hit_test(Point::new(10.0, 10.0), rect));

        // Emits only in AfterChildren phase so child content is blurred.
        assert!(
            blur.paint_primitives_for_phase(
                PaintPhase::BeforeChildren,
                rect,
                &DEFAULT_TEXT_METRICS
            )
            .is_empty()
        );
        let after =
            blur.paint_primitives_for_phase(PaintPhase::AfterChildren, rect, &DEFAULT_TEXT_METRICS);
        assert_eq!(after.len(), 1);
        assert!(matches!(after[0], Primitive::ProgressiveBlur { .. }));

        // Zero edges or zero max_blur emit no primitive (0 passes / 0 VRAM).
        assert!(
            ProgressiveBlur::new()
                .paint_primitives_for_phase(PaintPhase::AfterChildren, rect, &DEFAULT_TEXT_METRICS)
                .is_empty()
        );
        assert!(
            ProgressiveBlur::vertical(24.0, 24.0)
                .unwrap()
                .max_blur(0.0)
                .unwrap()
                .paint_primitives_for_phase(PaintPhase::AfterChildren, rect, &DEFAULT_TEXT_METRICS)
                .is_empty()
        );
    }
}
