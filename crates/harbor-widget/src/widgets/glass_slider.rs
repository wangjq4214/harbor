//! Reusable `GlassSlider` control with draggable `Thumb` lens, velocity flick
//! coasting, magnetic tick detents, step quantization, end-of-track rubber-banding,
//! keyboard navigation, and opaque fallback.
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
use crate::construction::IntoChildView;
use crate::decoration::{Border, BorderRadius, BoxDecoration};
use crate::glass::{GlassMaterial, Lens, LensConfig, LensInput, PointerKind};
use crate::layout::{Point, Size};
use crate::paint::Paint;
use crate::scene::primitive::Color;
use crate::theme::ColorConfigError;
use crate::view::{BuildCx, Component, View};
use crate::widgets::glass_surface::{
    GlassLensHandle, default_opaque_border, default_opaque_fill, default_opaque_knob_fill,
};
use crate::widgets::slider::{
    SLIDER_RUBBER_BAND_RANGE_DP, SLIDER_THUMB_REST_HEIGHT_DP, SLIDER_THUMB_REST_WIDTH_DP,
    SliderInteractive, SliderState, slider_track_span, slider_value_to_x, validate_slider_range,
    validate_slider_step,
};
pub use crate::widgets::slider::{project_flick_value, rubber_band_overscroll, snap_slider_value};
use crate::widgets::stack::LoosePosition;
use crate::widgets::{
    DecoratedBox, FocusHandle, LayoutObserver, LensContentCapture, SizedBox, Stack, Transform,
};
use std::rc::Rc;

const DEFAULT_HEIGHT_DP: f32 = 36.0;
const MIN_HEIGHT_DP: f32 = 24.0;
const DEFAULT_TRACK_HEIGHT_DP: f32 = 6.0;
const MIN_TRACK_HEIGHT_DP: f32 = 2.0;
const DEFAULT_TRACK_WIDTH_DP: f32 = 240.0;
const THUMB_LIFTED_WIDTH_DP: f32 = 32.0;
const THUMB_LIFTED_HEIGHT_DP: f32 = 32.0;

/// Caller-controlled Liquid Glass slider with `Thumb` lens lift, `Drift` coasting
/// distortion, velocity flick projection, magnetic tick detents, end-of-track
/// rubber-banding, keyboard navigation, and opaque fallback.
#[derive(Clone)]
pub struct GlassSlider {
    value: f32,
    min: f32,
    max: f32,
    step: Option<f32>,
    ticks: Vec<f32>,
    style: GlassStyle,
    glass_enabled: bool,
    height: f32,
    track_height: f32,
    active_color: Color,
    inactive_color: Option<Color>,
    disabled: bool,
    preview_lifted: bool,
    focus_handle: Option<FocusHandle>,
    pointer_kind: PointerKind,
    opaque_fill: Option<Color>,
    opaque_border: Option<Border>,
    on_change: Option<Rc<dyn Fn(f32)>>,
    on_commit: Option<Rc<dyn Fn(f32)>>,
}

impl GlassSlider {
    /// Creates a caller-controlled `GlassSlider` with initial `value` in default `[0.0, 1.0]`.
    pub fn new(value: f32) -> Self {
        Self {
            value: if value.is_finite() { value } else { 0.0 },
            min: 0.0,
            max: 1.0,
            step: None,
            ticks: Vec::new(),
            style: GlassStyle::regular().dark(true),
            glass_enabled: true,
            height: DEFAULT_HEIGHT_DP,
            track_height: DEFAULT_TRACK_HEIGHT_DP,
            active_color: Color::from_srgb_u8(64, 156, 255, 255),
            inactive_color: None,
            disabled: false,
            preview_lifted: false,
            focus_handle: None,
            pointer_kind: PointerKind::Mouse,
            opaque_fill: None,
            opaque_border: None,
            on_change: None,
            on_commit: None,
        }
    }

    /// Configures `[min, max]` range (`max > min`, both finite).
    pub fn range(mut self, min: f32, max: f32) -> Result<Self, crate::LayoutConfigError> {
        validate_slider_range("GlassSlider.min", "GlassSlider.max", min, max)?;
        self.min = min;
        self.max = max;
        self.ticks.retain(|t| *t >= min && *t <= max);
        Ok(self)
    }

    /// Configures discrete step increment (`step > 0.0`, finite).
    pub fn step(mut self, step: f32) -> Result<Self, crate::LayoutConfigError> {
        validate_slider_step("GlassSlider.step", step)?;
        self.step = Some(step);
        Ok(self)
    }

    /// Configures magnetic tick detents inside `[min, max]`.
    pub fn ticks(mut self, ticks: impl IntoIterator<Item = f32>) -> Self {
        let mut clean: Vec<f32> = ticks
            .into_iter()
            .filter(|t| t.is_finite() && *t >= self.min && *t <= self.max)
            .collect();
        clean.sort_by(|a, b| a.total_cmp(b));
        clean.dedup_by(|a, b| (*a - *b).abs() <= 1e-5);
        self.ticks = clean;
        self
    }

    /// Emits value changes during drag, flick projection, or keyboard stepping.
    pub fn on_change(mut self, callback: impl Fn(f32) + 'static) -> Self {
        self.on_change = Some(Rc::new(callback));
        self
    }

    /// Emits the final committed value on pointer release (including flick projection) or keyboard step.
    pub fn on_commit(mut self, callback: impl Fn(f32) + 'static) -> Self {
        self.on_commit = Some(Rc::new(callback));
        self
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

    pub fn height(mut self, height: f32) -> Result<Self, crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar("GlassSlider.height", height)?;
        self.height = height.max(MIN_HEIGHT_DP);
        Ok(self)
    }

    pub fn track_height(mut self, track_height: f32) -> Result<Self, crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar("GlassSlider.track_height", track_height)?;
        self.track_height = track_height.max(MIN_TRACK_HEIGHT_DP);
        Ok(self)
    }

    pub fn active_color(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassSlider.active_color", color)?;
        self.active_color = color;
        Ok(self)
    }

    pub fn inactive_color(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassSlider.inactive_color", color)?;
        self.inactive_color = Some(color);
        Ok(self)
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Forces the thumb into its lifted `Thumb` lens state (useful for previews and GPU tests).
    pub const fn preview_lifted(mut self, lifted: bool) -> Self {
        self.preview_lifted = lifted;
        self
    }

    pub const fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus_handle = Some(handle);
        self
    }

    pub fn opaque_fill(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassSlider.opaque_fill", color)?;
        self.opaque_fill = Some(color);
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.opaque_border = Some(border);
        self
    }
}

impl Component for GlassSlider {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(SliderState::default);
        cx.track(&state);
        let cur = *state.read();

        let track_w = if cur.track_size.width > 1.0 {
            cur.track_size.width
        } else {
            DEFAULT_TRACK_WIDTH_DP
        };
        let height = self.height;
        let track_h = self.track_height.min(height - 4.0).max(MIN_TRACK_HEIGHT_DP);
        let (min_x, _max_x, usable_w) = slider_track_span(track_w);

        let clamped_val = if cur.pressed {
            cur.drag_value.unwrap_or(self.value)
        } else {
            self.value
        }
        .clamp(self.min, self.max);
        let target_cx = slider_value_to_x(clamped_val, self.min, self.max, min_x, usable_w);
        let lifted = !self.disabled && (cur.pressed || self.preview_lifted);

        let over_target = if cur.pressed { cur.overscroll_x } else { 0.0 };
        let over_anim = cx.use_animated_f32(
            over_target,
            TransitionSpec::spring(SpringSpec::from_response_damping(0.24, 0.72)),
        );
        let over = over_anim.value();

        let dark = self.style.is_dark();
        let glass_enabled = self.glass_enabled && self.style.enabled;
        let lens_cfg = LensConfig {
            lifted_material: GlassMaterial::Thumb,
            dark,
            rest_size: Size::new(SLIDER_THUMB_REST_WIDTH_DP, SLIDER_THUMB_REST_HEIGHT_DP),
            lifted_size: Size::new(THUMB_LIFTED_WIDTH_DP, THUMB_LIFTED_HEIGHT_DP),
            rest_radius: SLIDER_THUMB_REST_HEIGHT_DP * 0.5,
            lifted_radius: THUMB_LIFTED_HEIGHT_DP * 0.5,
            ..LensConfig::default()
        };
        let lens_out = Lens::use_motion(
            cx,
            lens_cfg,
            LensInput {
                lifted,
                target_center: Point::new(target_cx, height * 0.5),
                pointer_kind: self.pointer_kind,
                acceleration: None,
            },
        );

        let theme = cx.theme();
        let focus_ring = theme.button.focus_ring;
        let track_radius = BorderRadius::all(track_h * 0.5).expect("valid track radius");
        let track_top = ((height - track_h) * 0.5).max(0.0);

        let mut inactive_color = self.inactive_color.unwrap_or_else(|| {
            if dark {
                Color::from_srgb_u8(120, 128, 142, 92)
            } else {
                Color::from_srgb_u8(140, 148, 166, 84)
            }
        });
        let mut active_color = self.active_color;
        if self.disabled {
            inactive_color.a *= 0.45;
            active_color.a *= 0.45;
        }

        let fill_width = lens_out.center.x.clamp(0.0, track_w);
        let mut track_stack = Stack::new()
            .push_child(
                LoosePosition::new(Point::new(0.0, track_top)).child(
                    DecoratedBox::new(
                        BoxDecoration::new()
                            .try_paint(Paint::Solid(if glass_enabled {
                                inactive_color
                            } else {
                                self.opaque_fill
                                    .or(self.style.fallback_fill)
                                    .unwrap_or_else(|| default_opaque_fill(dark))
                            }))
                            .expect("valid inactive track fill")
                            .border(if cur.focused {
                                Border::all(focus_ring, 2.0).expect("valid focus ring")
                            } else if glass_enabled {
                                Border::all(Color::TRANSPARENT, 0.0).expect("valid border")
                            } else {
                                self.opaque_border
                                    .or(self.style.fallback_border)
                                    .unwrap_or_else(|| default_opaque_border(dark))
                            })
                            .border_radius(track_radius),
                    )
                    .child(SizedBox::new(Size::new(track_w, track_h)).expect("valid track size")),
                ),
            )
            .push_child(
                LoosePosition::new(Point::new(0.0, track_top)).child(
                    DecoratedBox::new(
                        BoxDecoration::new()
                            .try_paint(Paint::Solid(active_color))
                            .expect("valid active track fill")
                            .border_radius(track_radius),
                    )
                    .child(SizedBox::new(Size::new(fill_width, track_h)).expect("valid fill size")),
                ),
            );

        for &tick in &self.ticks {
            let tick_x = slider_value_to_x(tick, self.min, self.max, min_x, usable_w);
            let tick_color = if tick <= clamped_val {
                Color::from_srgb_u8(255, 255, 255, 190)
            } else if dark {
                Color::from_srgb_u8(210, 218, 232, 130)
            } else {
                Color::from_srgb_u8(60, 68, 86, 130)
            };
            let dot_size = 4.0;
            let dot = LoosePosition::new(Point::new(
                (tick_x - dot_size * 0.5).max(0.0),
                ((height - dot_size) * 0.5).max(0.0),
            ))
            .child(
                DecoratedBox::new(
                    BoxDecoration::new()
                        .try_paint(Paint::Solid(tick_color))
                        .expect("valid tick color")
                        .border_radius(BorderRadius::all(dot_size * 0.5).expect("tick radius")),
                )
                .child(SizedBox::new(Size::new(dot_size, dot_size)).expect("valid dot size")),
            );
            track_stack = track_stack.push_child(dot);
        }

        let thumb_left = (lens_out.center.x - lens_out.size.width * 0.5).max(0.0);
        let thumb_top = (lens_out.center.y - lens_out.size.height * 0.5).max(0.0);
        let thumb_fill = default_opaque_knob_fill(self.disabled, theme.button.disabled.foreground);
        let positioned_thumb = GlassLensHandle {
            output: lens_out,
            position: Point::new(thumb_left, thumb_top),
            material: GlassMaterial::Thumb,
            tint: self.style.tint,
            dark,
            glass_enabled,
            disabled: self.disabled,
            rest_disc_alpha: Some(0.94),
            opaque_fill: thumb_fill,
            opaque_border: default_opaque_border(dark),
        }
        .into_view();

        let stack_view = track_stack.push_child(positioned_thumb).into_child_view();
        let content: View = if glass_enabled {
            LensContentCapture::new()
                .child(stack_view)
                .into_child_view()
        } else {
            stack_view
        };

        let over_ratio = (over.abs() / SLIDER_RUBBER_BAND_RANGE_DP).clamp(0.0, 1.0);
        let stretch_sx = 1.0 + over_ratio * 0.08;
        let stretch_sy = 1.0 - over_ratio * 0.04;
        let stretch_tx = over * 0.35;
        let rubber_wrapped = Transform::scale_xy(stretch_sx, stretch_sy)
            .and_then(|tf| tf.with_translate(stretch_tx, 0.0))
            .unwrap_or_else(|_| Transform::identity())
            .child(
                SizedBox::height(height)
                    .expect("valid height")
                    .child(content),
            );

        let st_layout = state.clone();
        let observed = LayoutObserver::new(move |rect| {
            let mut next = *st_layout.read();
            if next.track_size != rect.size() {
                next.track_size = rect.size();
                st_layout.set(next);
            }
        })
        .child(rubber_wrapped);

        View::new(
            SliderInteractive {
                state,
                value: clamped_val,
                min: self.min,
                max: self.max,
                step: self.step,
                ticks: self.ticks.clone(),
                disabled: self.disabled,
                focus_handle: self.focus_handle,
                on_change: self.on_change.clone(),
                on_commit: self.on_commit.clone(),
            },
            vec![observed.into_child_view()],
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_slider_value_handles_ticks_step_and_bounds() {
        let ticks = [0.0, 25.0, 50.0, 75.0, 100.0];
        // Within 4% of 100.0 (= 4.0) snaps magnetically to 50.0.
        assert_eq!(snap_slider_value(52.5, 0.0, 100.0, None, &ticks), 50.0);
        // Outside magnetic range with no step stays continuous.
        assert!((snap_slider_value(36.0, 0.0, 100.0, None, &ticks) - 36.0).abs() < 1e-5);
        // Step quantizes when outside magnetic tick range.
        assert_eq!(snap_slider_value(37.0, 0.0, 100.0, Some(5.0), &[]), 35.0);
        // Clamps out-of-range inputs.
        assert_eq!(snap_slider_value(-10.0, 0.0, 100.0, None, &[]), 0.0);
        assert_eq!(snap_slider_value(150.0, 0.0, 100.0, None, &[]), 100.0);
    }

    #[test]
    fn project_flick_value_coasts_past_release_and_snaps() {
        let ticks = [0.0, 25.0, 50.0, 75.0, 100.0];
        // Below velocity threshold stays at current snapped value.
        assert_eq!(
            project_flick_value(40.0, 60.0, 200.0, 0.0, 100.0, None, &ticks),
            40.0
        );
        // Fast rightward flick coasts past 40 -> projects ~36dp/200dp = +18 -> ~58,
        // and bounded by max travel.
        let coasted = project_flick_value(40.0, 500.0, 200.0, 0.0, 100.0, Some(10.0), &[]);
        assert!((70.0..=90.0).contains(&coasted));
    }

    #[test]
    fn rubber_band_overscroll_is_zero_inside_and_bounded_outside() {
        assert_eq!(rubber_band_overscroll(100.0, 17.0, 223.0), 0.0);
        let left = rubber_band_overscroll(-40.0, 17.0, 223.0);
        assert!(left < 0.0 && left > -SLIDER_RUBBER_BAND_RANGE_DP);
        let right = rubber_band_overscroll(300.0, 17.0, 223.0);
        assert!(right > 0.0 && right < SLIDER_RUBBER_BAND_RANGE_DP);
    }

    #[test]
    fn slider_builders_validate_range_step_and_colors() {
        assert!(GlassSlider::new(0.5).range(10.0, 10.0).is_err());
        assert!(GlassSlider::new(0.5).range(10.0, 5.0).is_err());
        assert!(GlassSlider::new(0.5).range(f32::NAN, 5.0).is_err());
        assert!(GlassSlider::new(0.5).step(0.0).is_err());
        assert!(GlassSlider::new(0.5).step(-1.0).is_err());
        assert!(GlassSlider::new(0.5).height(f32::INFINITY).is_err());
        assert!(
            GlassSlider::new(0.5)
                .active_color(Color {
                    r: f32::NAN,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0
                })
                .is_err()
        );
    }
}
