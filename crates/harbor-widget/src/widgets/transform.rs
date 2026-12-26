use crate::{
    DecorationError,
    layout::{BoxConstraints, Point, Rect, Size},
    scene::VisualTransform,
    text::TextMetrics,
    view::{AnyView, BuildCx, Component, View},
};

/// Layout-neutral 2D visual transform wrapper (`scale_x`, `scale_y`, `translate`).
///
/// `Transform` deforms descendant primitives (`Quad`, `Border`, `Icon`, `Text`,
/// `BackdropFilter::glass`, `GlassGroup`, `ProgressiveBlur`) together during GPU
/// encoding without altering layout geometry or hit-testing bounds.
///
/// When `scale == (1.0, 1.0)` and `translate == (0.0, 0.0)` ([`VisualTransform::is_identity`]),
/// renderers execute a zero-resampling fast path so resting UI text and icons stay pixel-exact.
/// Terminal [`crate::ExternalSurface`] primitives always bypass visual transforms.
#[derive(Clone)]
pub struct Transform {
    scale_x: f32,
    scale_y: f32,
    translate_x: f32,
    translate_y: f32,
    /// Relative pivot inside the widget's layout rect (`(0.5, 0.5)` = center).
    origin_fraction: (f32, f32),
    /// Optional explicit origin in logical window coordinates (overrides `origin_fraction`).
    explicit_origin: Option<Point>,
    child: Option<View>,
}

impl Default for Transform {
    fn default() -> Self {
        Self::identity()
    }
}

impl Transform {
    /// Creates an identity `Transform` (`scale = (1, 1)`, `translate = (0, 0)`, center pivot).
    pub const fn identity() -> Self {
        Self {
            scale_x: 1.0,
            scale_y: 1.0,
            translate_x: 0.0,
            translate_y: 0.0,
            origin_fraction: (0.5, 0.5),
            explicit_origin: None,
            child: None,
        }
    }

    /// Creates a `Transform` from a validated [`VisualTransform`] using its explicit origin.
    pub fn from_visual(transform: VisualTransform) -> Result<Self, DecorationError> {
        let valid = transform.validate()?;
        Ok(Self {
            scale_x: valid.scale_x,
            scale_y: valid.scale_y,
            translate_x: valid.translate_x,
            translate_y: valid.translate_y,
            origin_fraction: (0.5, 0.5),
            explicit_origin: Some(valid.origin),
            child: None,
        })
    }

    /// Creates a uniform-scale `Transform` pivoted at the widget's center.
    pub fn scale(scale: f32) -> Result<Self, DecorationError> {
        Self::identity().with_scale(scale)
    }

    /// Creates a non-uniform `(scale_x, scale_y)` `Transform` pivoted at the widget's center.
    pub fn scale_xy(scale_x: f32, scale_y: f32) -> Result<Self, DecorationError> {
        Self::identity().with_scale_xy(scale_x, scale_y)
    }

    /// Creates a translation `Transform` in logical dp.
    pub fn translate(dx: f32, dy: f32) -> Result<Self, DecorationError> {
        Self::identity().with_translate(dx, dy)
    }

    /// Sets uniform `(scale, scale)` (must be finite and strictly positive).
    pub fn with_scale(self, scale: f32) -> Result<Self, DecorationError> {
        self.with_scale_xy(scale, scale)
    }

    /// Sets independent `(scale_x, scale_y)` (both must be finite and strictly positive).
    pub fn with_scale_xy(mut self, scale_x: f32, scale_y: f32) -> Result<Self, DecorationError> {
        if !scale_x.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "transform.scale_x",
            });
        }
        if !scale_y.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "transform.scale_y",
            });
        }
        if scale_x <= 0.0 {
            return Err(DecorationError::Negative {
                field: "transform.scale_x",
            });
        }
        if scale_y <= 0.0 {
            return Err(DecorationError::Negative {
                field: "transform.scale_y",
            });
        }
        self.scale_x = scale_x;
        self.scale_y = scale_y;
        Ok(self)
    }

    /// Sets visual translation `(dx, dy)` in logical dp (must be finite).
    pub fn with_translate(mut self, dx: f32, dy: f32) -> Result<Self, DecorationError> {
        if !dx.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "transform.translate_x",
            });
        }
        if !dy.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "transform.translate_y",
            });
        }
        self.translate_x = dx;
        self.translate_y = dy;
        Ok(self)
    }

    /// Sets the relative pivot inside this widget's layout rect (`(0.0, 0.0)` = top-left,
    /// `(0.5, 0.5)` = center, `(1.0, 1.0)` = bottom-right). Clears any explicit origin.
    pub fn origin_fraction(mut self, fx: f32, fy: f32) -> Result<Self, DecorationError> {
        if !fx.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "transform.origin.x",
            });
        }
        if !fy.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "transform.origin.y",
            });
        }
        self.origin_fraction = (fx, fy);
        self.explicit_origin = None;
        Ok(self)
    }

    /// Sets an explicit pivot in logical window coordinates.
    pub fn origin(mut self, origin: Point) -> Result<Self, DecorationError> {
        if !origin.x.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "transform.origin.x",
            });
        }
        if !origin.y.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "transform.origin.y",
            });
        }
        self.explicit_origin = Some(origin);
        Ok(self)
    }

    /// Attaches the single child subtree to visually transform.
    pub fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }

    /// Resolves the [`VisualTransform`] for the given laid-out rectangle.
    pub fn resolve(&self, rect: Rect) -> VisualTransform {
        let origin = self.explicit_origin.unwrap_or_else(|| {
            let size = rect.size();
            Point::new(
                rect.min.x + size.width * self.origin_fraction.0,
                rect.min.y + size.height * self.origin_fraction.1,
            )
        });
        VisualTransform {
            origin,
            scale_x: self.scale_x,
            scale_y: self.scale_y,
            translate_x: self.translate_x,
            translate_y: self.translate_y,
        }
    }
}

impl Component for Transform {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::new(self.clone(), self.child.iter().cloned().collect(), None)
    }
}

impl crate::WithChildren for Transform {
    type Capability = crate::SingleChild;
    fn with_children(
        mut self,
        children: crate::Children,
    ) -> Result<Self, crate::ChildConstructionError> {
        children.into_single("Transform", &mut self.child)?;
        Ok(self)
    }
}

impl AnyView for Transform {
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

    fn visual_transform(&self, rect: Rect) -> Option<VisualTransform> {
        let resolved = self.resolve(rect);
        (!resolved.is_identity()).then_some(resolved)
    }
}

/// Scoped foreground content capture wrapper (`uContent`) for lifted `Lens` controls.
///
/// Wrap a control's foreground labels/icons together with its lifted
/// [`crate::BackdropFilter::glass`] (configured with [`crate::GlassSpec::lens_content`])
/// inside `LensContentCapture`. During GPU encoding, `frame_encoder` rasterizes the
/// foreground content items into a pooled `uContent` scratch texture aligned with the
/// backdrop area so `backdrop.wgsl` refracts/magnifies the labels independently of the
/// background behind the control and renders 7-tap RGB chromatic edge fringe.
///
/// `LensContentCapture` is layout- and hit-test-neutral. Terminal [`crate::ExternalSurface`]
/// primitives are never captured into `uContent`.
#[derive(Clone, Default)]
pub struct LensContentCapture {
    child: Option<View>,
}

impl LensContentCapture {
    pub const fn new() -> Self {
        Self { child: None }
    }

    pub fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }
}

impl Component for LensContentCapture {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::new(self.clone(), self.child.iter().cloned().collect(), None)
    }
}

impl crate::WithChildren for LensContentCapture {
    type Capability = crate::SingleChild;
    fn with_children(
        mut self,
        children: crate::Children,
    ) -> Result<Self, crate::ChildConstructionError> {
        children.into_single("LensContentCapture", &mut self.child)?;
        Ok(self)
    }
}

impl AnyView for LensContentCapture {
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

    fn is_lens_content_capture(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glass::{GlassSpec, LensContentSpec};
    use crate::runtime::Runtime;
    use crate::scene::primitive::{Color, Primitive};
    use crate::scene::{LensCaptureMarker, SceneGraph};
    use crate::{
        BackdropFilter, BorderRadius, ExternalSurface, Padding, SizedBox, Stack, TextLabel,
    };
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Instant;

    #[test]
    fn visual_transform_validation_identity_fast_path_and_composition() {
        assert!(VisualTransform::IDENTITY.is_identity());
        assert!(
            VisualTransform::new(Point::new(50.0, 25.0), 1.0, 1.0, 0.0, 0.0)
                .unwrap()
                .is_identity()
        );
        assert!(
            !VisualTransform::new(Point::ZERO, 1.05, 1.0, 0.0, 0.0)
                .unwrap()
                .is_identity()
        );
        assert!(
            !VisualTransform::new(Point::ZERO, 1.0, 1.0, 2.0, 0.0)
                .unwrap()
                .is_identity()
        );

        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(
                VisualTransform::new(Point::new(invalid, 0.0), 1.0, 1.0, 0.0, 0.0).err(),
                Some(DecorationError::NonFinite {
                    field: "transform.origin.x"
                })
            );
            assert_eq!(
                VisualTransform::new(Point::ZERO, invalid, 1.0, 0.0, 0.0).err(),
                Some(DecorationError::NonFinite {
                    field: "transform.scale_x"
                })
            );
            assert_eq!(
                VisualTransform::new(Point::ZERO, 1.0, 1.0, invalid, 0.0).err(),
                Some(DecorationError::NonFinite {
                    field: "transform.translate_x"
                })
            );
        }
        for non_positive in [0.0, -0.5, -1.0] {
            assert_eq!(
                VisualTransform::new(Point::ZERO, non_positive, 1.0, 0.0, 0.0).err(),
                Some(DecorationError::Negative {
                    field: "transform.scale_x"
                })
            );
            assert_eq!(
                VisualTransform::new(Point::ZERO, 1.0, non_positive, 0.0, 0.0).err(),
                Some(DecorationError::Negative {
                    field: "transform.scale_y"
                })
            );
        }

        // Composition matches sequential point evaluation.
        let outer = VisualTransform::new(Point::new(40.0, 20.0), 1.5, 0.8, 10.0, -5.0).unwrap();
        let inner = VisualTransform::new(Point::new(12.0, 8.0), 1.2, 1.4, -3.0, 6.0).unwrap();
        let composed = outer.compose(inner);
        let p = Point::new(25.0, 15.0);
        let seq = outer.transform_point(inner.transform_point(p));
        let direct = composed.transform_point(p);
        assert!((seq.x - direct.x).abs() < 1e-4);
        assert!((seq.y - direct.y).abs() < 1e-4);

        // LensContentSpec validation rejects non-finite / negative / zero scale.
        assert!(LensContentSpec::default().validate().is_ok());
        assert_eq!(
            LensContentSpec::new(f32::NAN, 1.0, 0.5, 8.0).err(),
            Some(DecorationError::NonFinite {
                field: "lens.content_refract"
            })
        );
        assert_eq!(
            LensContentSpec::new(4.0, 0.0, 0.5, 8.0).err(),
            Some(DecorationError::Negative {
                field: "lens.content_scale"
            })
        );
        assert_eq!(
            LensContentSpec::new(4.0, 1.1, -0.1, 8.0).err(),
            Some(DecorationError::Negative {
                field: "lens.fringe"
            })
        );
    }

    #[test]
    fn transform_preserves_layout_dimensions_and_diffs_on_transform_only_changes() {
        let observed_rect: Rc<RefCell<Option<Rect>>> = Rc::new(RefCell::new(None));
        let params = crate::Signal::new((1.0f32, 0.0f32));

        struct Harness {
            params: crate::Signal<(f32, f32)>,
            observed_rect: Rc<RefCell<Option<Rect>>>,
        }
        impl Component for Harness {
            fn build(&self, cx: &mut BuildCx) -> View {
                cx.track(&self.params);
                let (scale, dx) = *self.params.read();
                let obs = Rc::clone(&self.observed_rect);
                Padding::trbl(10.0, 0.0, 0.0, 20.0)
                    .unwrap()
                    .child(
                        Transform::scale(scale)
                            .unwrap()
                            .with_translate(dx, 0.0)
                            .unwrap()
                            .child(
                                crate::LayoutObserver::new(move |rect| {
                                    *obs.borrow_mut() = Some(rect)
                                })
                                .child(
                                    SizedBox::new(Size::new(100.0, 40.0))
                                        .unwrap()
                                        .background(Color::RED)
                                        .unwrap(),
                                ),
                            ),
                    )
                    .build(cx)
            }
        }

        let mut rt = Runtime::new();
        rt.set_viewport(crate::renderer::Viewport::new(400, 200, 1.0));
        rt.set_root(Harness {
            params: params.clone(),
            observed_rect: Rc::clone(&observed_rect),
        });
        rt.update(Instant::now());
        let rect_identity = *observed_rect.borrow();
        let items_identity = crate::__bench::paint_only(&mut rt);

        params.set((1.25, 12.0));
        rt.update(Instant::now());
        let rect_scaled = *observed_rect.borrow();
        let items_scaled = crate::__bench::paint_only(&mut rt);

        // Layout dimensions and position are strictly unchanged by visual Transform.
        assert_eq!(
            rect_identity,
            Some(Rect::from_min_size(
                Point::new(20.0, 10.0),
                Size::new(100.0, 40.0)
            ))
        );
        assert_eq!(rect_scaled, rect_identity);

        // SceneGraph detects transform-only change as a modification with stable ID.
        let mut graph = SceneGraph::new();
        let d1 = graph.diff(items_identity);
        assert_eq!(d1.added.len(), 1);
        assert!(d1.added[0].transform.is_identity());
        let d2 = graph.diff(items_scaled);
        assert!(d2.added.is_empty());
        assert!(d2.removed.is_empty());
        assert_eq!(d2.modified.len(), 1);
        assert_eq!(d2.modified[0].id, d1.added[0].id);
        assert!(!d2.modified[0].transform.is_identity());
        assert_eq!(d2.modified[0].transform.scale_x, 1.25);
        assert_eq!(d2.modified[0].transform.translate_x, 12.0);
    }

    #[test]
    fn external_surface_never_receives_non_identity_transform_or_lens_capture() {
        let root = Transform::scale(1.3).unwrap().child(
            LensContentCapture::new().child(
                Stack::new()
                    .push_child(
                        SizedBox::new(Size::new(80.0, 40.0))
                            .unwrap()
                            .child(TextLabel::new("Label")),
                    )
                    .push_child(
                        ExternalSurface::new(99)
                            .child(SizedBox::new(Size::new(80.0, 40.0)).unwrap()),
                    )
                    .push_child(
                        BackdropFilter::glass(
                            GlassSpec::lens(true).lens_content(Some(LensContentSpec::default())),
                        )
                        .border_radius(BorderRadius::all(12.0).unwrap())
                        .child(SizedBox::new(Size::new(80.0, 40.0)).unwrap()),
                    ),
            ),
        );

        let mut rt = Runtime::new();
        rt.set_viewport(crate::renderer::Viewport::new(400, 200, 1.0));
        rt.set_root(root);
        rt.update(Instant::now());
        let items = crate::__bench::paint_only(&mut rt);

        let mut saw_external = false;
        let mut saw_content = false;
        let mut saw_lens = false;
        for item in &items {
            match &item.primitive {
                Primitive::External { .. } => {
                    saw_external = true;
                    assert!(
                        item.transform.is_identity(),
                        "ExternalSurface must never receive non-identity VisualTransform"
                    );
                    assert_eq!(
                        item.lens_capture, None,
                        "ExternalSurface must never be placed in a lens capture scope"
                    );
                }
                Primitive::Text { .. } => {
                    saw_content = true;
                    assert!(!item.transform.is_identity());
                    assert!(matches!(
                        item.lens_capture,
                        Some(LensCaptureMarker::Content { .. })
                    ));
                }
                Primitive::Glass { .. } => {
                    saw_lens = true;
                    assert!(!item.transform.is_identity());
                    assert!(matches!(
                        item.lens_capture,
                        Some(LensCaptureMarker::Lens { .. })
                    ));
                }
                _ => {}
            }
        }
        assert!(saw_external && saw_content && saw_lens);
    }
}
