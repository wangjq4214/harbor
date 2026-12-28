//! Reusable `GlassHighlight` pointer/focus-following sliding highlight capsule.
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
use crate::animation::{SpringSpec, TransitionSpec};
use crate::construction::{
    ChildConstructionError, Children, IntoChildView, SingleChild, WithChildren,
};
use crate::decoration::{Border, BorderRadius, BoxDecoration};
use crate::layout::{Point, Rect, Size};
use crate::paint::Paint;
use crate::scene::primitive::Color;
use crate::signal::Signal;
use crate::theme::ColorConfigError;
use crate::view::{BuildCx, Component, View};
use crate::widgets::glass_surface::LoosePosition;
use crate::widgets::{BackdropFilter, DecoratedBox, SizedBox, Stack};

/// Reactive controller holding the active local target rectangle for [`GlassHighlight`].
#[derive(Clone)]
pub struct GlassHighlightController {
    target: Signal<Option<Rect>>,
}

impl Default for GlassHighlightController {
    fn default() -> Self {
        Self::new()
    }
}

impl GlassHighlightController {
    pub fn new() -> Self {
        Self {
            target: Signal::new(None),
        }
    }

    pub fn set(&self, rect: Option<Rect>) {
        if *self.target.read() != rect {
            self.target.set(rect);
        }
    }

    pub fn show(&self, rect: Rect) {
        self.set(Some(rect));
    }

    pub fn clear(&self) {
        self.set(None);
    }

    pub fn rect(&self) -> Option<Rect> {
        *self.target.read()
    }
}

/// Pointer- or focus-following sliding Liquid Glass highlight capsule.
///
/// Wraps a list/menu/rail subtree (`SingleChild`) and smoothly animates a glass
/// (or opaque fallback) capsule behind the currently hovered or focused row.
/// Honors `Theme.reduced_motion` by snapping immediately with `0` `Poll` frames.
#[derive(Clone)]
pub struct GlassHighlight {
    style: GlassStyle,
    glass_enabled: bool,
    border_radius: BorderRadius,
    spring: SpringSpec,
    target_rect: Option<Rect>,
    controller: Option<GlassHighlightController>,
    opaque_fill: Option<Color>,
    opaque_border: Option<Border>,
    child: Option<View>,
}

impl Default for GlassHighlight {
    fn default() -> Self {
        Self::new()
    }
}

impl GlassHighlight {
    pub fn new() -> Self {
        Self {
            style: GlassStyle::clear().dark(true),
            glass_enabled: true,
            border_radius: BorderRadius::all(12.0).expect("valid highlight radius"),
            spring: SpringSpec::from_response_damping(0.24, 0.84),
            target_rect: None,
            controller: None,
            opaque_fill: None,
            opaque_border: None,
            child: None,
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

    pub const fn border_radius(mut self, radius: BorderRadius) -> Self {
        self.border_radius = radius;
        self
    }

    pub const fn spring(mut self, spring: SpringSpec) -> Self {
        self.spring = spring;
        self
    }

    /// Declaratively sets the active local target rectangle for the sliding capsule.
    pub const fn target_rect(mut self, rect: Option<Rect>) -> Self {
        self.target_rect = rect;
        self
    }

    /// Binds a reactive [`GlassHighlightController`] (takes precedence over `target_rect`).
    pub fn controller(mut self, controller: GlassHighlightController) -> Self {
        self.controller = Some(controller);
        self
    }

    pub fn opaque_fill(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassHighlight.opaque_fill", color)?;
        self.opaque_fill = Some(color);
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.opaque_border = Some(border);
        self
    }

    pub fn child(mut self, child: impl IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }
}

impl WithChildren for GlassHighlight {
    type Capability = SingleChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        children.into_single("GlassHighlight", &mut self.child)?;
        Ok(self)
    }
}

impl Component for GlassHighlight {
    fn build(&self, cx: &mut BuildCx) -> View {
        let active_rect = if let Some(ctrl) = &self.controller {
            cx.track(&ctrl.target);
            *ctrl.target.read()
        } else {
            self.target_rect
        };

        let last_rect = cx.use_state(|| Rect::from_min_size(Point::ZERO, Size::ZERO));
        let ever_had_rect = cx.use_state(|| active_rect.is_some());
        let was_active = cx.use_state(|| active_rect.is_some());
        if let Some(r) = active_rect
            && *last_rect.read() != r
        {
            last_rect.set(r);
        }
        let target = active_rect.unwrap_or_else(|| *last_rect.read());
        let transition = TransitionSpec::Spring(self.spring);

        // Snap geometry whenever transitioning from hidden -> visible so the capsule
        // never flies in from `(0, 0, 0, 0)` or a stale previous position, and snap
        // alpha on the very first appearance (or when completely unconfigured) so
        // initial layout / inert instances settle without Poll frames.
        let unconfigured = self.controller.is_none() && self.target_rect.is_none();
        let snap_geometry = active_rect.is_some() && !*was_active.read();
        let snap_alpha = (snap_geometry && !*ever_had_rect.read()) || unconfigured;

        let x = cx
            .use_animated_f32_immediate(target.min.x, snap_geometry, transition)
            .value();
        let y = cx
            .use_animated_f32_immediate(target.min.y, snap_geometry, transition)
            .value();
        let w = cx
            .use_animated_f32_immediate(target.size().width.max(0.0), snap_geometry, transition)
            .value();
        let h = cx
            .use_animated_f32_immediate(target.size().height.max(0.0), snap_geometry, transition)
            .value();
        let alpha = cx
            .use_animated_f32_immediate(
                if active_rect.is_some() { 1.0 } else { 0.0 },
                snap_alpha,
                transition,
            )
            .value();

        if *was_active.read() != active_rect.is_some() {
            was_active.set(active_rect.is_some());
        }
        if active_rect.is_some() && !*ever_had_rect.read() {
            ever_had_rect.set(true);
        }

        let capsule_layer: View = if alpha > 0.02 && w > 0.5 && h > 0.5 {
            let capsule_box = SizedBox::new(Size::new(w, h)).expect("valid highlight size");
            let surface: View = if self.glass_enabled && self.style.enabled {
                BackdropFilter::glass(self.style)
                    .border_radius(self.border_radius)
                    .child(capsule_box)
                    .into_child_view()
            } else {
                let mut fill = self
                    .opaque_fill
                    .or(self.style.fallback_fill)
                    .unwrap_or_else(|| {
                        if self.style.is_dark() {
                            Color::from_srgb_u8(74, 96, 136, 220)
                        } else {
                            Color::from_srgb_u8(198, 214, 240, 220)
                        }
                    });
                fill.a = (fill.a * alpha.clamp(0.0, 1.0)).clamp(0.0, 1.0);
                let mut deco = BoxDecoration::new()
                    .try_paint(Paint::Solid(fill))
                    .expect("valid highlight fill")
                    .border_radius(self.border_radius);
                if let Some(border) = self.opaque_border.or(self.style.fallback_border) {
                    deco = deco.border(border);
                }
                DecoratedBox::new(deco).child(capsule_box).into_child_view()
            };
            LoosePosition::new(Point::new(x, y))
                .child(surface)
                .into_child_view()
        } else {
            SizedBox::new(Size::ZERO)
                .expect("zero size")
                .into_child_view()
        };

        let mut stack = Stack::new().push_child(capsule_layer);
        if let Some(child) = &self.child {
            stack = stack.push_child(child.clone());
        }
        stack.build(cx)
    }
}
