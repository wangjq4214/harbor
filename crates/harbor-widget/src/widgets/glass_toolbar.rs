//! Reusable `GlassToolbar`, `GlassToolbarSpacer`, and `GlassToolbarSeparator`
//! backed by `GlassGroup` multi-shape SDF melting.
//!
//! Adapted from Glass-HQ/liquid-glass (MIT).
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

use crate::GlassStyle;
use crate::construction::{
    ChildConstructionError, Children, IntoChildView, Keyed, MultiChild, WithChildren,
};
use crate::decoration::{Border, BorderRadius, DecorationError};
use crate::layout::{CrossAxisAlignment, Insets, LayoutConfigError, Size};
use crate::scene::primitive::Color;
use crate::theme::ColorConfigError;
use crate::view::{BuildCx, Component, View};
use crate::widgets::glass_surface::{opaque_surface_decoration, tone_muted_foreground};
use crate::widgets::{DecoratedBox, GlassGroup, Padding, Row, SizedBox, Spacer};
use std::any::TypeId;

/// Flexible spacer inside a [`GlassToolbar`] that splits adjacent controls into
/// separate melted [`GlassGroup`] islands.
#[derive(Clone, Copy, Debug, Default)]
pub struct GlassToolbarSpacer;

impl GlassToolbarSpacer {
    pub const fn new() -> Self {
        Self
    }
}

impl Component for GlassToolbarSpacer {
    fn build(&self, cx: &mut BuildCx) -> View {
        Spacer::new().build(cx)
    }
}

/// Thin vertical divider inside a [`GlassToolbar`] segment that keeps the
/// enclosing [`GlassGroup`] intact.
#[derive(Clone, Copy, Debug)]
pub struct GlassToolbarSeparator {
    height: f32,
    thickness: f32,
    color: Option<Color>,
}

impl Default for GlassToolbarSeparator {
    fn default() -> Self {
        Self::new()
    }
}

impl GlassToolbarSeparator {
    pub const fn new() -> Self {
        Self {
            height: 20.0,
            thickness: 1.0,
            color: None,
        }
    }

    pub fn height(mut self, height: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("GlassToolbarSeparator.height", height)?;
        self.height = height;
        Ok(self)
    }

    pub fn thickness(mut self, thickness: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar(
            "GlassToolbarSeparator.thickness",
            thickness,
        )?;
        self.thickness = thickness;
        Ok(self)
    }

    pub fn color(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassToolbarSeparator.color", color)?;
        self.color = Some(color);
        Ok(self)
    }
}

impl Component for GlassToolbarSeparator {
    fn build(&self, cx: &mut BuildCx) -> View {
        let mut color = self
            .color
            .unwrap_or_else(|| tone_muted_foreground(cx, true));
        if self.color.is_none() {
            color.a *= 0.35;
        }
        Padding::new(Insets::symmetric(4.0, 0.0))
            .expect("valid separator padding")
            .child(
                SizedBox::new(Size::new(self.thickness, self.height))
                    .expect("validated separator size")
                    .background(color)
                    .expect("validated separator color"),
            )
            .build(cx)
    }
}

/// Horizontal Liquid Glass toolbar backed by [`GlassGroup`] SDF melting.
///
/// Adjacent child controls melt smoothly together inside a single `GlassGroup`.
/// Inserting a [`GlassToolbarSpacer`] splits the toolbar into independent melted
/// `GlassGroup` islands separated by flexible space.
#[derive(Clone)]
pub struct GlassToolbar {
    style: GlassStyle,
    glass_enabled: bool,
    melt: f32,
    soft: f32,
    gap: f32,
    padding: Insets,
    border_radius: BorderRadius,
    opaque_fill: Option<Color>,
    opaque_border: Option<Border>,
    children: Vec<View>,
}

impl Default for GlassToolbar {
    fn default() -> Self {
        Self::new()
    }
}

impl GlassToolbar {
    pub fn new() -> Self {
        Self {
            style: GlassStyle::regular().dark(true),
            glass_enabled: true,
            melt: 6.0,
            soft: 0.0,
            gap: 8.0,
            padding: Insets::all(4.0),
            border_radius: BorderRadius::all(20.0).expect("valid toolbar radius"),
            opaque_fill: None,
            opaque_border: None,
            children: Vec::new(),
        }
    }

    pub const fn glass_style(mut self, style: GlassStyle) -> Self {
        self.style = style;
        self
    }

    /// Enables or disables glass rendering (`false` emits `0` glass primitives).
    pub const fn glass_enabled(mut self, enabled: bool) -> Self {
        self.glass_enabled = enabled;
        self
    }

    pub fn melt(mut self, melt: f32) -> Result<Self, DecorationError> {
        let validated = GlassGroup::new(self.style).melt(melt)?;
        self.melt = validated.melt_radius();
        Ok(self)
    }

    pub fn soft(mut self, soft: f32) -> Result<Self, DecorationError> {
        let validated = GlassGroup::new(self.style).soft(soft)?;
        self.soft = validated.soft_radius();
        Ok(self)
    }

    pub fn gap(mut self, gap: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("GlassToolbar.gap", gap)?;
        self.gap = gap;
        Ok(self)
    }

    pub fn padding(mut self, padding: impl Into<Insets>) -> Result<Self, LayoutConfigError> {
        let insets = padding.into();
        insets.validate()?;
        self.padding = insets;
        Ok(self)
    }

    pub const fn border_radius(mut self, radius: BorderRadius) -> Self {
        self.border_radius = radius;
        self
    }

    pub fn opaque_fill(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassToolbar.opaque_fill", color)?;
        self.opaque_fill = Some(color);
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.opaque_border = Some(border);
        self
    }

    /// Replaces all toolbar children.
    pub fn children<I, C>(mut self, children: I) -> Self
    where
        I: IntoIterator<Item = C>,
        C: IntoChildView,
    {
        self.children = children
            .into_iter()
            .map(IntoChildView::into_child_view)
            .collect();
        self
    }

    /// Appends one child to the toolbar.
    pub fn push_child(mut self, child: impl IntoChildView) -> Self {
        self.children.push(child.into_child_view());
        self
    }

    /// Appends multiple children to the toolbar.
    pub fn extend_children<I, C>(mut self, children: I) -> Self
    where
        I: IntoIterator<Item = C>,
        C: IntoChildView,
    {
        self.children
            .extend(children.into_iter().map(IntoChildView::into_child_view));
        self
    }

    fn is_spacer(view: &View) -> bool {
        let ty = view.widget_type();
        ty == TypeId::of::<GlassToolbarSpacer>() || ty == TypeId::of::<Keyed<GlassToolbarSpacer>>()
    }

    fn build_segment(&self, segment: Vec<View>) -> View {
        let row = Row::new()
            .gap(self.gap)
            .expect("validated toolbar gap")
            .cross_axis_alignment(CrossAxisAlignment::Center)
            .children(segment);
        let padded = Padding::new(self.padding)
            .expect("validated toolbar padding")
            .child(row);
        if self.glass_enabled && self.style.enabled {
            GlassGroup::new(self.style)
                .melt(self.melt)
                .expect("validated toolbar melt")
                .soft(self.soft)
                .expect("validated toolbar soft")
                .child(padded)
                .into_child_view()
        } else {
            let deco = opaque_surface_decoration(
                self.style.is_dark(),
                self.border_radius,
                self.opaque_fill.or(self.style.fallback_fill),
                self.opaque_border.or(self.style.fallback_border),
            );
            DecoratedBox::new(deco).child(padded).into_child_view()
        }
    }
}

impl WithChildren for GlassToolbar {
    type Capability = MultiChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        self.children = children.into_views();
        Ok(self)
    }
}

impl Component for GlassToolbar {
    fn build(&self, cx: &mut BuildCx) -> View {
        let mut outer = Row::new().cross_axis_alignment(CrossAxisAlignment::Center);
        let mut current_segment: Vec<View> = Vec::new();

        for child in &self.children {
            if Self::is_spacer(child) {
                if !current_segment.is_empty() {
                    let seg = std::mem::take(&mut current_segment);
                    outer = outer.push_child(self.build_segment(seg));
                }
                outer = outer.push_child(Spacer::new());
            } else {
                current_segment.push(child.clone());
            }
        }
        if !current_segment.is_empty() {
            outer = outer.push_child(self.build_segment(current_segment));
        }
        outer.build(cx)
    }
}
