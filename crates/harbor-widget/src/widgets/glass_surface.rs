//! Reusable `GlassSurface` container with optional interactive `Flex` + `Glow` physics,
//! `Auto Tone` contrast helpers, and opaque/HighContrast degradation.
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

use crate::construction::{
    ChildConstructionError, Children, IntoChildView, SingleChild, WithChildren,
};
use crate::decoration::{Border, BorderRadius, BoxDecoration};
use crate::glass::motion::lens::LensOutput;
use crate::glass::{
    GlassFlex, GlassFlexConfig, GlassFlexInput, GlassGlow, GlassMaterial, PointerKind,
};
use crate::input::event::{PointerButton, PointerPhase};
use crate::input::event_ctx::EventHandled;
use crate::layout::{Insets, Point, Rect};
use crate::paint::Paint;
use crate::scene::primitive::Color;
use crate::theme::ColorConfigError;
use crate::view::{BuildCx, Component, View};
pub(crate) use crate::widgets::stack::LoosePosition;
use crate::widgets::{
    BackdropFilter, DecoratedBox, LayoutObserver, Padding, PointerListener, SizedBox, Transform,
};
use crate::{GlassStyle, GlassTone};

/// Default opaque fallback fill color when glass rendering is disabled.
pub(crate) fn default_opaque_fill(dark: bool) -> Color {
    if dark {
        Color::from_srgb_u8(34, 39, 50, 255)
    } else {
        Color::from_srgb_u8(238, 241, 248, 255)
    }
}

/// Default opaque fallback border when glass rendering is disabled.
pub(crate) fn default_opaque_border(dark: bool) -> Border {
    let color = if dark {
        Color::from_srgb_u8(84, 94, 114, 255)
    } else {
        Color::from_srgb_u8(168, 178, 198, 255)
    };
    Border::all(color, 1.0).expect("valid default opaque border")
}

/// Builds an opaque `BoxDecoration` used when a glass control degrades to solid rendering.
pub(crate) fn opaque_surface_decoration(
    dark: bool,
    radius: BorderRadius,
    fill: Option<Color>,
    border: Option<Border>,
) -> BoxDecoration {
    BoxDecoration::new()
        .try_paint(Paint::Solid(
            fill.unwrap_or_else(|| default_opaque_fill(dark)),
        ))
        .expect("validated opaque fill")
        .border(border.unwrap_or_else(|| default_opaque_border(dark)))
        .border_radius(radius)
}

/// Default opaque knob/thumb fill color for glass controls when degraded to opaque mode.
pub(crate) fn default_opaque_knob_fill(disabled: bool, disabled_fg: Color) -> Color {
    if disabled {
        Color {
            a: disabled_fg.a * 0.65,
            ..disabled_fg
        }
    } else {
        Color::from_srgb_u8(248, 250, 254, 255)
    }
}

/// Wraps `inner` with a 2px keyboard focus ring border when `focused` is true.
pub(crate) fn focus_ring_frame(
    focused: bool,
    focus_ring: Color,
    radius: BorderRadius,
    inner: View,
) -> View {
    if focused {
        DecoratedBox::new(
            BoxDecoration::new()
                .border(Border::all(focus_ring, 2.0).expect("valid focus ring"))
                .border_radius(radius),
        )
        .child(inner)
        .into_child_view()
    } else {
        inner
    }
}

/// Wraps `child` in either a live `BackdropFilter::glass(style)` surface or the
/// matching solid opaque `DecoratedBox` fallback when glass rendering is disabled.
pub(crate) fn surface_or_opaque(
    style: GlassStyle,
    glass_enabled: bool,
    radius: BorderRadius,
    opaque_fill: Option<Color>,
    opaque_border: Option<Border>,
    child: View,
) -> View {
    if glass_enabled && style.enabled {
        BackdropFilter::glass(style)
            .border_radius(radius)
            .child(child)
            .into_child_view()
    } else {
        let deco = opaque_surface_decoration(
            style.is_dark(),
            radius,
            opaque_fill.or(style.fallback_fill),
            opaque_border.or(style.fallback_border),
        );
        DecoratedBox::new(deco).child(child).into_child_view()
    }
}

/// Shared floating `Lens` handle/pill overlay builder for `GlassSwitch`, `GlassSlider`,
/// `GlassPad`, `GlassSegmentedControl`, and `GlassTabBar`.
pub(crate) struct GlassLensHandle {
    pub output: LensOutput,
    pub position: Point,
    pub material: GlassMaterial,
    pub tint: Option<Color>,
    pub dark: bool,
    pub glass_enabled: bool,
    pub disabled: bool,
    /// When `Some(alpha)`, paints a resting solid white disc scaled by `(1.0 - lift)`
    /// inside the lens (used for resting Switch/Slider/Pad knobs). When `None`, leaves
    /// the lens interior transparent (used for floating Segmented/TabBar pills).
    pub rest_disc_alpha: Option<f32>,
    pub opaque_fill: Color,
    pub opaque_border: Border,
}

impl GlassLensHandle {
    pub(crate) fn into_view(self) -> View {
        let radius = BorderRadius::all(self.output.corner_radius).unwrap_or_default();
        let sized = SizedBox::new(self.output.size).expect("valid lens handle size");
        let body: View = if self.glass_enabled {
            let inner: View = if let Some(base_alpha) = self.rest_disc_alpha {
                let disc_alpha = (1.0_f32 - self.output.lift).max(0.0)
                    * if self.disabled { 0.55 } else { base_alpha };
                DecoratedBox::new(
                    BoxDecoration::new()
                        .try_paint(Paint::Solid(Color::from_srgb(1.0, 1.0, 1.0, disc_alpha)))
                        .expect("valid lens disc fill")
                        .border_radius(radius),
                )
                .child(sized)
                .into_child_view()
            } else {
                sized.into_child_view()
            };
            let glass = BackdropFilter::from_spec(
                self.output
                    .glass_spec(self.material, self.dark)
                    .tint(self.tint),
            )
            .border_radius(radius)
            .child(inner);
            Transform::scale_xy(self.output.transform.scale_x, self.output.transform.scale_y)
                .and_then(|tf| {
                    tf.with_translate(
                        self.output.transform.translate_x,
                        self.output.transform.translate_y,
                    )
                })
                .unwrap_or_else(|_| Transform::identity())
                .child(glass)
                .into_child_view()
        } else {
            let deco = BoxDecoration::new()
                .try_paint(Paint::Solid(self.opaque_fill))
                .expect("valid opaque handle fill")
                .border(self.opaque_border)
                .border_radius(radius);
            DecoratedBox::new(deco).child(sized).into_child_view()
        };
        LoosePosition::new(self.position)
            .child(body)
            .into_child_view()
    }
}

/// Resolves the primary foreground text/icon color honoring `Auto Tone` (`cx.glass_tone()`).
pub(crate) fn tone_foreground(cx: &BuildCx, default_dark: bool) -> Color {
    let dark = cx
        .glass_tone()
        .unwrap_or_else(|| GlassTone::from_dark(default_dark))
        .is_dark();
    if dark {
        Color::from_srgb_u8(245, 247, 252, 255)
    } else {
        Color::from_srgb_u8(20, 24, 34, 255)
    }
}

/// Resolves a secondary/muted foreground color honoring `Auto Tone` (`cx.glass_tone()`).
pub(crate) fn tone_muted_foreground(cx: &BuildCx, default_dark: bool) -> Color {
    let dark = cx
        .glass_tone()
        .unwrap_or_else(|| GlassTone::from_dark(default_dark))
        .is_dark();
    if dark {
        Color::from_srgb_u8(186, 194, 212, 235)
    } else {
        Color::from_srgb_u8(66, 74, 92, 235)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SurfacePointerState {
    hovered: bool,
    pressed: bool,
    press_origin: Point,
    pointer_pos: Point,
    drag_delta: Point,
    bounds: Option<Rect>,
}

impl Default for SurfacePointerState {
    fn default() -> Self {
        Self {
            hovered: false,
            pressed: false,
            press_origin: Point::ZERO,
            pointer_pos: Point::ZERO,
            drag_delta: Point::ZERO,
            bounds: None,
        }
    }
}

/// Reusable Liquid Glass surface container with optional tactile `Flex` + `Glow`
/// interaction and automatic opaque fallback when glass is disabled.
#[derive(Clone)]
pub struct GlassSurface {
    style: GlassStyle,
    glass_enabled: bool,
    border_radius: BorderRadius,
    padding: Insets,
    interactive: bool,
    flex_config: GlassFlexConfig,
    pointer_kind: PointerKind,
    opaque_fill: Option<Color>,
    opaque_border: Option<Border>,
    child: Option<View>,
}

impl Default for GlassSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl GlassSurface {
    /// Creates a `Regular` dark Liquid Glass surface with 16 dp Squircle corners.
    pub fn new() -> Self {
        Self {
            style: GlassStyle::regular().dark(true),
            glass_enabled: true,
            border_radius: BorderRadius::all(16.0).expect("valid default radius"),
            padding: Insets::all(0.0),
            interactive: false,
            flex_config: GlassFlexConfig::default(),
            pointer_kind: PointerKind::Mouse,
            opaque_fill: None,
            opaque_border: None,
            child: None,
        }
    }

    /// Creates a `GlassSurface` configured with the given [`GlassStyle`].
    pub fn with_style(style: GlassStyle) -> Self {
        Self {
            style,
            ..Self::new()
        }
    }

    /// Sets the semantic [`GlassStyle`].
    pub const fn glass_style(mut self, style: GlassStyle) -> Self {
        self.style = style;
        self
    }

    /// Enables or disables glass rendering. When `false`, degrades to an opaque
    /// `DecoratedBox` emitting `0` glass primitives.
    pub const fn glass_enabled(mut self, enabled: bool) -> Self {
        self.glass_enabled = enabled;
        self
    }

    /// Sets the surface corner radius.
    pub const fn border_radius(mut self, radius: BorderRadius) -> Self {
        self.border_radius = radius;
        self
    }

    /// Sets uniform or structured interior padding.
    pub fn padding(mut self, padding: impl Into<Insets>) -> Result<Self, crate::LayoutConfigError> {
        let insets = padding.into();
        insets.validate()?;
        self.padding = insets;
        Ok(self)
    }

    /// Enables interactive press/drag `Flex` deformation and pointer `Glow`.
    pub const fn interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self
    }

    /// Customizes the opaque fallback fill color used when `glass_enabled == false`.
    pub fn opaque_fill(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassSurface.opaque_fill", color)?;
        self.opaque_fill = Some(color);
        Ok(self)
    }

    /// Customizes the opaque fallback border used when `glass_enabled == false`.
    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.opaque_border = Some(border);
        self
    }

    /// Replaces the single child slot.
    pub fn child(mut self, child: impl IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }
}

impl WithChildren for GlassSurface {
    type Capability = SingleChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        children.into_single("GlassSurface", &mut self.child)?;
        Ok(self)
    }
}

impl Component for GlassSurface {
    fn build(&self, cx: &mut BuildCx) -> View {
        let inner: View = match self.child.clone() {
            Some(child) if self.padding != Insets::all(0.0) => Padding::new(self.padding)
                .expect("validated GlassSurface padding")
                .child(child)
                .into_child_view(),
            Some(child) => child,
            None => Padding::new(self.padding)
                .expect("validated GlassSurface padding")
                .into_child_view(),
        };

        if !self.interactive {
            return self.wrap_surface(inner, GlassGlow::NONE);
        }

        let state = cx.use_state(SurfacePointerState::default);
        cx.track(&state);
        let cur = *state.read();
        let origin = cur
            .bounds
            .map(|r| Point::new((r.min.x + r.max.x) * 0.5, (r.min.y + r.max.y) * 0.5))
            .unwrap_or(cur.pointer_pos);

        let flex_out = GlassFlex::use_motion(
            cx,
            self.flex_config,
            GlassFlexInput {
                pressed: cur.pressed,
                hovered: cur.hovered,
                pointer_position: cur.pointer_pos,
                drag_delta: cur.drag_delta,
                origin,
                pointer_kind: self.pointer_kind,
                release_impulse: None,
            },
        );

        let surface = self.wrap_surface(inner, flex_out.glow);
        let transformed =
            Transform::scale_xy(flex_out.transform.scale_x, flex_out.transform.scale_y)
                .and_then(|tf| {
                    tf.with_translate(
                        flex_out.transform.translate_x,
                        flex_out.transform.translate_y,
                    )
                })
                .unwrap_or_else(|_| Transform::identity())
                .child(surface);

        let st_layout = state.clone();
        let observed = LayoutObserver::new(move |rect| {
            let mut next = *st_layout.read();
            if next.bounds != Some(rect) {
                next.bounds = Some(rect);
                st_layout.set(next);
            }
        })
        .child(transformed);

        let st_ptr = state;
        PointerListener::new()
            .on_pointer(move |event, ctx, rect| {
                let mut next = *st_ptr.read();
                let inside = rect.contains(event.position);
                match event.phase {
                    PointerPhase::Move => {
                        next.pointer_pos = event.position;
                        next.hovered = inside || next.pressed;
                        if next.pressed {
                            next.drag_delta = Point::new(
                                event.position.x - next.press_origin.x,
                                event.position.y - next.press_origin.y,
                            );
                        }
                        if next != *st_ptr.read() {
                            st_ptr.set(next);
                        }
                        if next.pressed {
                            EventHandled::Handled
                        } else {
                            EventHandled::Ignored
                        }
                    }
                    PointerPhase::Down if event.button == PointerButton::Left && inside => {
                        next.pressed = true;
                        next.hovered = true;
                        next.press_origin = event.position;
                        next.pointer_pos = event.position;
                        next.drag_delta = Point::ZERO;
                        ctx.capture_pointer(event.pointer_id);
                        st_ptr.set(next);
                        EventHandled::Handled
                    }
                    PointerPhase::Up if next.pressed => {
                        next.pressed = false;
                        next.hovered = inside;
                        next.pointer_pos = event.position;
                        next.drag_delta = Point::ZERO;
                        ctx.release_pointer(event.pointer_id);
                        st_ptr.set(next);
                        EventHandled::Handled
                    }
                    PointerPhase::Cancel => {
                        if next.pressed {
                            ctx.release_pointer(event.pointer_id);
                        }
                        next.pressed = false;
                        next.hovered = false;
                        next.drag_delta = Point::ZERO;
                        if next != *st_ptr.read() {
                            st_ptr.set(next);
                        }
                        EventHandled::Ignored
                    }
                    _ => EventHandled::Ignored,
                }
            })
            .child(observed)
            .build(cx)
    }
}

impl GlassSurface {
    fn wrap_surface(&self, inner: View, glow: GlassGlow) -> View {
        if self.glass_enabled && self.style.enabled {
            BackdropFilter::from_spec(self.style.to_spec().glow(glow))
                .border_radius(self.border_radius)
                .child(inner)
                .into_child_view()
        } else {
            let deco = opaque_surface_decoration(
                self.style.is_dark(),
                self.border_radius,
                self.opaque_fill.or(self.style.fallback_fill),
                self.opaque_border.or(self.style.fallback_border),
            );
            DecoratedBox::new(deco).child(inner).into_child_view()
        }
    }
}
