//! Multi-shape SDF glass melting container adapted from Glass-HQ/liquid-glass (MIT).
//!
//! Copyright (c) 2026 Glass HQ
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

use crate::{
    DecorationError, GlassStyle, GlassToneMode,
    glass::MAX_GLASS_SHAPES,
    layout::{BoxConstraints, Point, Rect, Size},
    text::TextMetrics,
    view::{AnyView, BuildCx, Component, GlassGroupConfig, View},
};

/// Maximum finite smooth-union `melt` or Clark `soft` distance (in logical dp).
pub const MAX_GLASS_BLEND_DP: f32 = 128.0;

/// Melts up to 8 descendant glass shapes into one unified SDF contour.
///
/// `GlassGroup` is a layout- and hit-test-neutral [`crate::SingleChild`] wrapper.
/// After descendants lay out, the paint pass collects up to [`MAX_GLASS_SHAPES`] (8)
/// descendant [`crate::BackdropFilter::glass`] shapes, suppresses their redundant
/// individual backdrop draws, and emits one merged [`crate::scene::primitive::Primitive::Glass`]
/// behind all descendant foreground content. Overflow shapes beyond 8 remain intact as
/// individual glass primitives rather than being dropped.
#[derive(Clone)]
pub struct GlassGroup {
    style: GlassStyle,
    melt: f32,
    soft: f32,
    child: Option<View>,
}

impl Default for GlassGroup {
    fn default() -> Self {
        Self::new(GlassStyle::default())
    }
}

impl GlassGroup {
    /// Creates a new `GlassGroup` with the given semantic [`GlassStyle`] and zero `melt`/`soft`.
    pub const fn new(style: GlassStyle) -> Self {
        Self {
            style,
            melt: 0.0,
            soft: 0.0,
            child: None,
        }
    }

    /// Sets the smooth-union `melt` radius (in logical dp, `>= 0`, finite, capped at 128 dp).
    ///
    /// Modulated by opposing shape normals so adjacent facing controls fuse smoothly
    /// while parallel outer edges stay crisp.
    pub fn melt(mut self, melt: f32) -> Result<Self, DecorationError> {
        if !melt.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "glass_group.melt",
            });
        }
        if melt < 0.0 {
            return Err(DecorationError::Negative {
                field: "glass_group.melt",
            });
        }
        self.melt = melt.min(MAX_GLASS_BLEND_DP);
        Ok(self)
    }

    /// Sets the Clark-formula `soft` distance-field blur radius (in logical dp, `>= 0`, finite, capped at 128 dp).
    ///
    /// Blends overlapping shapes unconditionally and softens the SDF boundary transition.
    pub fn soft(mut self, soft: f32) -> Result<Self, DecorationError> {
        if !soft.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "glass_group.soft",
            });
        }
        if soft < 0.0 {
            return Err(DecorationError::Negative {
                field: "glass_group.soft",
            });
        }
        self.soft = soft.min(MAX_GLASS_BLEND_DP);
        Ok(self)
    }

    /// Replaces the semantic [`GlassStyle`] used for the merged contour.
    pub const fn glass_style(mut self, style: GlassStyle) -> Self {
        self.style = style;
        self
    }

    /// Attaches the single child subtree whose descendant glass surfaces will be grouped.
    pub fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }

    /// Configured glass style.
    pub const fn glass_style_config(&self) -> GlassStyle {
        self.style
    }

    /// Effective smooth-union `melt` radius in logical dp.
    pub const fn melt_radius(&self) -> f32 {
        self.melt
    }

    /// Effective Clark-formula `soft` radius in logical dp.
    pub const fn soft_radius(&self) -> f32 {
        self.soft
    }

    /// Maximum number of shapes merged into one group primitive (`8`).
    pub const fn max_shapes() -> usize {
        MAX_GLASS_SHAPES
    }
}

impl Component for GlassGroup {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::new(self.clone(), self.child.iter().cloned().collect(), None)
    }
}

impl crate::WithChildren for GlassGroup {
    type Capability = crate::SingleChild;
    fn with_children(
        mut self,
        children: crate::Children,
    ) -> Result<Self, crate::ChildConstructionError> {
        children.into_single("GlassGroup", &mut self.child)?;
        Ok(self)
    }
}

impl AnyView for GlassGroup {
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

    fn glass_group_config(&self) -> Option<GlassGroupConfig> {
        Some(GlassGroupConfig {
            spec: self.style.to_spec(),
            melt: self.melt,
            soft: self.soft,
        })
    }

    fn glass_appearance(&self) -> Option<(GlassToneMode, bool)> {
        Some((self.style.tone, self.style.base_dark))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Runtime;
    use crate::scene::primitive::Primitive;
    use crate::{BackdropFilter, BorderRadius, Row, SizedBox, TextLabel};
    use std::time::Instant;

    #[test]
    fn validates_melt_and_soft_and_preserves_layout_and_hit_testing() {
        let base = GlassGroup::new(GlassStyle::regular().dark(true));
        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(
                base.clone().melt(invalid).err(),
                Some(DecorationError::NonFinite {
                    field: "glass_group.melt"
                })
            );
            assert_eq!(
                base.clone().soft(invalid).err(),
                Some(DecorationError::NonFinite {
                    field: "glass_group.soft"
                })
            );
        }
        assert_eq!(
            base.clone().melt(-0.5).err(),
            Some(DecorationError::Negative {
                field: "glass_group.melt"
            })
        );
        assert_eq!(
            base.clone().soft(-1.0).err(),
            Some(DecorationError::Negative {
                field: "glass_group.soft"
            })
        );

        let capped = base.melt(f32::MAX).unwrap().soft(f32::MAX).unwrap();
        assert_eq!(capped.melt_radius(), MAX_GLASS_BLEND_DP);
        assert_eq!(capped.soft_radius(), MAX_GLASS_BLEND_DP);

        let size = Size::new(140.0, 48.0);
        let rect = Rect::from_min_size(Point::new(10.0, 10.0), size);
        assert_eq!(
            capped.layout_children(
                BoxConstraints::loose(size),
                &[size],
                &crate::runtime::DEFAULT_TEXT_METRICS
            ),
            (size, vec![Point::ZERO])
        );
        assert!(!capped.hit_test(Point::new(20.0, 20.0), rect));
    }

    #[test]
    fn collects_one_to_eight_shapes_suppresses_individual_draws_and_handles_overflow() {
        for count in [1usize, 2, 8, 10] {
            let mut row = Row::new().gap(6.0).unwrap();
            for i in 0..count {
                row = row.push_child(
                    BackdropFilter::glass(GlassStyle::clear().dark(true))
                        .border_radius(BorderRadius::all(10.0).unwrap())
                        .child(
                            SizedBox::new(Size::new(30.0, 30.0))
                                .unwrap()
                                .child(TextLabel::new(format!("{i}"))),
                        ),
                );
            }
            let group_style = GlassStyle::regular().dark(true);
            let root = GlassGroup::new(group_style)
                .melt(12.0)
                .unwrap()
                .soft(2.0)
                .unwrap()
                .child(row);

            let mut rt = Runtime::new();
            rt.set_viewport(crate::renderer::Viewport::new(800, 200, 1.0));
            rt.set_root(root);
            rt.update(Instant::now());

            let items = crate::__bench::paint_only(&mut rt);
            let glass_items: Vec<&Primitive> = items
                .iter()
                .filter(|item| matches!(item.primitive, Primitive::Glass { .. }))
                .map(|item| &item.primitive)
                .collect();

            if count <= MAX_GLASS_SHAPES {
                assert_eq!(
                    glass_items.len(),
                    1,
                    "count={count}: expected 1 merged glass primitive"
                );
            } else {
                // First 8 shapes are merged into 1 primitive; overflow shapes stay as individual draws.
                assert_eq!(
                    glass_items.len(),
                    1 + (count - MAX_GLASS_SHAPES),
                    "count={count}: expected 1 merged + {} overflow glass primitives",
                    count - MAX_GLASS_SHAPES
                );
            }

            let merged = glass_items[0];
            match merged {
                Primitive::Glass {
                    shapes,
                    melt,
                    soft,
                    spec,
                    ..
                } => {
                    assert_eq!(shapes.len(), count.min(MAX_GLASS_SHAPES));
                    assert_eq!(*melt, 12.0);
                    assert_eq!(*soft, 2.0);
                    assert_eq!(spec, &group_style);
                }
                _ => unreachable!(),
            }

            // Merged glass must paint BEFORE all descendant text foreground primitives.
            let merged_order = items
                .iter()
                .find(|i| matches!(i.primitive, Primitive::Glass { .. }))
                .unwrap()
                .paint_order;
            for text_item in items
                .iter()
                .filter(|i| matches!(i.primitive, Primitive::Text { .. }))
            {
                assert!(
                    merged_order < text_item.paint_order,
                    "merged glass must paint behind descendant foreground labels"
                );
            }
        }
    }
}
