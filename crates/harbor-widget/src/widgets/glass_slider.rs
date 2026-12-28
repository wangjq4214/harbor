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
use crate::animation::{SpringSpec, TransitionSpec, band};
use crate::construction::IntoChildView;
use crate::decoration::{Border, BorderRadius, BoxDecoration};
use crate::effects::CursorShape;
use crate::glass::{GlassMaterial, Lens, LensConfig, LensInput, PointerKind};
use crate::input::event::{FocusEvent, Key, KeyboardEvent, PointerButton, PointerPhase, UiEvent};
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{BoxConstraints, Point, Rect, Size};
use crate::paint::Paint;
use crate::scene::primitive::Color;
use crate::signal::Signal;
use crate::text::TextMetrics;
use crate::theme::ColorConfigError;
use crate::view::{AnyView, BuildCx, Component, FocusMetadata, View};
use crate::widgets::glass_surface::{LoosePosition, default_opaque_border, default_opaque_fill};
use crate::widgets::{
    BackdropFilter, DecoratedBox, FocusHandle, LayoutObserver, LensContentCapture, SizedBox, Stack,
    Transform,
};
use std::rc::Rc;
use std::time::Instant;

const DEFAULT_HEIGHT_DP: f32 = 36.0;
const MIN_HEIGHT_DP: f32 = 24.0;
const DEFAULT_TRACK_HEIGHT_DP: f32 = 6.0;
const MIN_TRACK_HEIGHT_DP: f32 = 2.0;
const DEFAULT_TRACK_WIDTH_DP: f32 = 240.0;
const THUMB_REST_WIDTH_DP: f32 = 22.0;
const THUMB_REST_HEIGHT_DP: f32 = 22.0;
const THUMB_LIFTED_WIDTH_DP: f32 = 32.0;
const THUMB_LIFTED_HEIGHT_DP: f32 = 32.0;
const RUBBER_BAND_RANGE_DP: f32 = 28.0;
const TICK_MAGNET_FRACTION: f32 = 0.04;
const FLICK_MIN_VELOCITY_DP_S: f32 = 120.0;
const FLICK_PROJECTION_SECS: f32 = 0.18;
const FLICK_MAX_TRAVEL_FRACTION: f32 = 0.45;

#[derive(Clone, Copy, Debug, PartialEq)]
struct GlassSliderState {
    pressed: bool,
    focused: bool,
    track_size: Size,
    overscroll_x: f32,
    last_local_x: f32,
    last_time: Option<Instant>,
    velocity_x: f32,
    drag_value: Option<f32>,
}

impl Default for GlassSliderState {
    fn default() -> Self {
        Self {
            pressed: false,
            focused: false,
            track_size: Size::ZERO,
            overscroll_x: 0.0,
            last_local_x: 0.0,
            last_time: None,
            velocity_x: 0.0,
            drag_value: None,
        }
    }
}

/// Computes horizontal thumb travel bounds `(min_x, max_x, usable_width)` for a slider track.
pub(crate) fn slider_track_span(track_width: f32) -> (f32, f32, f32) {
    let half = THUMB_REST_WIDTH_DP * 0.5;
    let min_x = half.min(track_width * 0.5);
    let max_x = (track_width - half).max(min_x);
    let usable = (max_x - min_x).max(1.0);
    (min_x, max_x, usable)
}

/// Clamps and snaps `raw` to nearby `ticks` (magnetic within 4% of span) or `step`.
pub fn snap_slider_value(raw: f32, min: f32, max: f32, step: Option<f32>, ticks: &[f32]) -> f32 {
    if !min.is_finite() || !max.is_finite() || max <= min {
        return min;
    }
    let clamped = if raw.is_finite() {
        raw.clamp(min, max)
    } else {
        min
    };
    let span = max - min;
    if !ticks.is_empty() {
        let magnet = span * TICK_MAGNET_FRACTION;
        let mut best_tick = None;
        let mut best_dist = f32::INFINITY;
        for &tick in ticks {
            if tick.is_finite() {
                let d = (clamped - tick).abs();
                if d <= magnet && d < best_dist {
                    best_dist = d;
                    best_tick = Some(tick.clamp(min, max));
                }
            }
        }
        if let Some(tick) = best_tick {
            return tick;
        }
    }
    if let Some(s) = step
        && s.is_finite()
        && s > 0.0
    {
        let quantized = min + ((clamped - min) / s).round() * s;
        return quantized.clamp(min, max);
    }
    clamped
}

/// Projects a flick release value from pointer velocity (`dp/s`) and snaps to `step`/`ticks`.
pub fn project_flick_value(
    current: f32,
    velocity_dp_per_sec: f32,
    usable_width: f32,
    min: f32,
    max: f32,
    step: Option<f32>,
    ticks: &[f32],
) -> f32 {
    if !velocity_dp_per_sec.is_finite() || velocity_dp_per_sec.abs() < FLICK_MIN_VELOCITY_DP_S {
        return snap_slider_value(current, min, max, step, ticks);
    }
    let max_dx = usable_width.max(1.0) * FLICK_MAX_TRAVEL_FRACTION;
    let dx = (velocity_dp_per_sec * FLICK_PROJECTION_SECS).clamp(-max_dx, max_dx);
    let dv = (dx / usable_width.max(1.0)) * (max - min);
    snap_slider_value(current + dv, min, max, step, ticks)
}

/// Computes rubber-banded overscroll displacement beyond `[min_x, max_x]`.
pub fn rubber_band_overscroll(local_x: f32, min_x: f32, max_x: f32) -> f32 {
    if !local_x.is_finite() {
        return 0.0;
    }
    band(local_x, min_x, max_x, RUBBER_BAND_RANGE_DP) - local_x.clamp(min_x, max_x)
}

fn value_to_x(value: f32, min: f32, max: f32, min_x: f32, usable: f32) -> f32 {
    if max <= min {
        return min_x;
    }
    let frac = ((value - min) / (max - min)).clamp(0.0, 1.0);
    min_x + frac * usable
}

fn x_to_raw_value(local_x: f32, min: f32, max: f32, min_x: f32, usable: f32) -> f32 {
    if max <= min {
        return min;
    }
    let frac = ((local_x - min_x) / usable).clamp(0.0, 1.0);
    min + frac * (max - min)
}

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
        if !min.is_finite() {
            return Err(crate::LayoutConfigError {
                field: "GlassSlider.min",
                value: min,
            });
        }
        if !max.is_finite() || max <= min {
            return Err(crate::LayoutConfigError {
                field: "GlassSlider.max",
                value: max,
            });
        }
        self.min = min;
        self.max = max;
        self.ticks.retain(|t| *t >= min && *t <= max);
        Ok(self)
    }

    /// Configures discrete step increment (`step > 0.0`, finite).
    pub fn step(mut self, step: f32) -> Result<Self, crate::LayoutConfigError> {
        if !step.is_finite() || step <= 0.0 {
            return Err(crate::LayoutConfigError {
                field: "GlassSlider.step",
                value: step,
            });
        }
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

    pub(crate) const fn pointer_kind(mut self, kind: PointerKind) -> Self {
        self.pointer_kind = kind;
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
        let state = cx.use_state(GlassSliderState::default);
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
        let target_cx = value_to_x(clamped_val, self.min, self.max, min_x, usable_w);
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
            rest_size: Size::new(THUMB_REST_WIDTH_DP, THUMB_REST_HEIGHT_DP),
            lifted_size: Size::new(THUMB_LIFTED_WIDTH_DP, THUMB_LIFTED_HEIGHT_DP),
            rest_radius: THUMB_REST_HEIGHT_DP * 0.5,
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
            let tick_x = value_to_x(tick, self.min, self.max, min_x, usable_w);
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

        let content: View = if glass_enabled {
            let disc_alpha =
                (1.0 - lens_out.lift).max(0.0) * if self.disabled { 0.55 } else { 0.94 };
            let thumb_disc = DecoratedBox::new(
                BoxDecoration::new()
                    .try_paint(Paint::Solid(Color::from_srgb(1.0, 1.0, 1.0, disc_alpha)))
                    .expect("valid thumb disc fill")
                    .border_radius(BorderRadius::all(lens_out.corner_radius).unwrap_or_default()),
            )
            .child(SizedBox::new(lens_out.size).expect("valid thumb size"));

            let thumb_glass = BackdropFilter::from_spec(
                lens_out
                    .glass_spec(GlassMaterial::Thumb, dark)
                    .tint(self.style.tint),
            )
            .border_radius(BorderRadius::all(lens_out.corner_radius).unwrap_or_default())
            .child(thumb_disc);

            let thumb_tf =
                Transform::scale_xy(lens_out.transform.scale_x, lens_out.transform.scale_y)
                    .and_then(|tf| {
                        tf.with_translate(
                            lens_out.transform.translate_x,
                            lens_out.transform.translate_y,
                        )
                    })
                    .unwrap_or_else(|_| Transform::identity())
                    .child(thumb_glass);

            let positioned_thumb =
                LoosePosition::new(Point::new(thumb_left, thumb_top)).child(thumb_tf);

            LensContentCapture::new()
                .child(track_stack.push_child(positioned_thumb))
                .into_child_view()
        } else {
            let mut thumb_fill = if self.disabled {
                theme.button.disabled.foreground
            } else {
                Color::from_srgb_u8(248, 250, 254, 255)
            };
            if self.disabled {
                thumb_fill.a *= 0.65;
            }
            let thumb_deco = BoxDecoration::new()
                .try_paint(Paint::Solid(thumb_fill))
                .expect("valid opaque thumb fill")
                .border(default_opaque_border(dark))
                .border_radius(BorderRadius::all(lens_out.corner_radius).unwrap_or_default());
            let positioned_thumb = LoosePosition::new(Point::new(thumb_left, thumb_top)).child(
                DecoratedBox::new(thumb_deco)
                    .child(SizedBox::new(lens_out.size).expect("valid thumb size")),
            );
            track_stack.push_child(positioned_thumb).into_child_view()
        };

        let over_ratio = (over.abs() / RUBBER_BAND_RANGE_DP).clamp(0.0, 1.0);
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
            GlassSliderInteractive {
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

struct GlassSliderInteractive {
    state: Signal<GlassSliderState>,
    value: f32,
    min: f32,
    max: f32,
    step: Option<f32>,
    ticks: Vec<f32>,
    disabled: bool,
    focus_handle: Option<FocusHandle>,
    on_change: Option<Rc<dyn Fn(f32)>>,
    on_commit: Option<Rc<dyn Fn(f32)>>,
}

impl GlassSliderInteractive {
    fn emit_change(&self, val: f32) {
        if let Some(cb) = &self.on_change {
            cb(val);
        }
    }

    fn emit_commit(&self, val: f32) {
        if let Some(cb) = &self.on_commit {
            cb(val);
        }
    }

    fn step_delta(&self) -> f32 {
        self.step.unwrap_or((self.max - self.min) * 0.05)
    }

    fn step_adjacent_tick(&self, cur: f32, forward: bool) -> Option<f32> {
        if self.ticks.is_empty() {
            return None;
        }
        if forward {
            self.ticks
                .iter()
                .copied()
                .find(|t| *t > cur + 1e-4)
                .or_else(|| self.ticks.last().copied())
        } else {
            self.ticks
                .iter()
                .copied()
                .rev()
                .find(|t| *t < cur - 1e-4)
                .or_else(|| self.ticks.first().copied())
        }
    }
}

impl AnyView for GlassSliderInteractive {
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

    fn focus_metadata(&self) -> Option<FocusMetadata> {
        Some(FocusMetadata {
            enabled: !self.disabled,
            participates_in_tab_traversal: true,
            order: 0,
            handle: self.focus_handle.map(|h| h.0),
        })
    }

    fn pointer_cursor(&self) -> Option<CursorShape> {
        (!self.disabled).then_some(CursorShape::Pointer)
    }

    fn handle_event(&self, event: &UiEvent, ctx: &mut EventCtx, rect: Rect) -> EventHandled {
        if self.disabled {
            return EventHandled::Ignored;
        }
        match event {
            UiEvent::Pointer(pointer) => {
                let mut next = *self.state.read();
                let local_x = pointer.position.x - rect.min.x;
                let (min_x, max_x, usable_w) = slider_track_span(rect.size().width);
                let now = Instant::now();

                match pointer.phase {
                    PointerPhase::Down
                        if pointer.button == PointerButton::Left
                            && rect.contains(pointer.position) =>
                    {
                        let raw = x_to_raw_value(local_x, self.min, self.max, min_x, usable_w);
                        let snapped =
                            snap_slider_value(raw, self.min, self.max, self.step, &self.ticks);
                        next.pressed = true;
                        next.track_size = rect.size();
                        next.overscroll_x = rubber_band_overscroll(local_x, min_x, max_x);
                        next.last_local_x = local_x;
                        next.last_time = Some(now);
                        next.velocity_x = 0.0;
                        next.drag_value = Some(snapped);
                        ctx.capture_pointer(pointer.pointer_id);
                        ctx.request_focus_from_pointer();
                        self.state.set(next);
                        if (snapped - self.value).abs() > 1e-5 {
                            self.emit_change(snapped);
                        }
                        EventHandled::Handled
                    }
                    PointerPhase::Move if next.pressed => {
                        if let Some(prev_t) = next.last_time {
                            let dt = now.duration_since(prev_t).as_secs_f32();
                            if dt > 0.12 {
                                next.velocity_x = 0.0;
                            } else {
                                let inst_v = (local_x - next.last_local_x) / dt.max(0.004);
                                next.velocity_x = next.velocity_x * 0.45 + inst_v * 0.55;
                            }
                        }
                        next.overscroll_x = rubber_band_overscroll(local_x, min_x, max_x);
                        next.last_local_x = local_x;
                        next.last_time = Some(now);

                        let raw = x_to_raw_value(local_x, self.min, self.max, min_x, usable_w);
                        let snapped =
                            snap_slider_value(raw, self.min, self.max, self.step, &self.ticks);
                        let prev_val = next.drag_value.unwrap_or(self.value);
                        next.drag_value = Some(snapped);
                        self.state.set(next);
                        if (snapped - prev_val).abs() > 1e-5 {
                            self.emit_change(snapped);
                        }
                        EventHandled::Handled
                    }
                    PointerPhase::Up if next.pressed => {
                        let cur_val = next.drag_value.unwrap_or(self.value);
                        let vel = next.velocity_x;
                        next.pressed = false;
                        next.overscroll_x = 0.0;
                        next.last_time = None;
                        next.velocity_x = 0.0;
                        next.drag_value = None;
                        ctx.release_pointer(pointer.pointer_id);
                        self.state.set(next);

                        let final_val = project_flick_value(
                            cur_val,
                            vel,
                            usable_w,
                            self.min,
                            self.max,
                            self.step,
                            &self.ticks,
                        );
                        if (final_val - cur_val).abs() > 1e-5 {
                            self.emit_change(final_val);
                        }
                        self.emit_commit(final_val);
                        EventHandled::Handled
                    }
                    PointerPhase::Cancel if next.pressed => {
                        next.pressed = false;
                        next.overscroll_x = 0.0;
                        next.last_time = None;
                        next.velocity_x = 0.0;
                        next.drag_value = None;
                        ctx.release_pointer(pointer.pointer_id);
                        self.state.set(next);
                        EventHandled::Ignored
                    }
                    _ => EventHandled::Ignored,
                }
            }
            UiEvent::Focus(focus_event) => {
                let mut next = *self.state.read();
                let focused = match focus_event {
                    FocusEvent::GainedVisible => true,
                    FocusEvent::VisibilityChanged(v) => *v,
                    FocusEvent::Gained | FocusEvent::Lost => false,
                };
                if next.focused != focused {
                    next.focused = focused;
                    self.state.set(next);
                }
                EventHandled::Ignored
            }
            UiEvent::Keyboard(KeyboardEvent::KeyDown { key, .. }) => {
                let step = self.step_delta();
                let large = self
                    .step
                    .map(|s| s * 10.0)
                    .unwrap_or_else(|| (self.max - self.min) * 0.10);
                let next_val = match key {
                    Key::ArrowLeft | Key::ArrowDown => {
                        if self.step.is_none() && !self.ticks.is_empty() {
                            self.step_adjacent_tick(self.value, false)
                        } else {
                            Some(snap_slider_value(
                                self.value - step,
                                self.min,
                                self.max,
                                self.step,
                                &self.ticks,
                            ))
                        }
                    }
                    Key::ArrowRight | Key::ArrowUp => {
                        if self.step.is_none() && !self.ticks.is_empty() {
                            self.step_adjacent_tick(self.value, true)
                        } else {
                            Some(snap_slider_value(
                                self.value + step,
                                self.min,
                                self.max,
                                self.step,
                                &self.ticks,
                            ))
                        }
                    }
                    Key::PageDown => Some(snap_slider_value(
                        self.value - large,
                        self.min,
                        self.max,
                        self.step,
                        &self.ticks,
                    )),
                    Key::PageUp => Some(snap_slider_value(
                        self.value + large,
                        self.min,
                        self.max,
                        self.step,
                        &self.ticks,
                    )),
                    Key::Home => Some(self.min),
                    Key::End => Some(self.max),
                    _ => None,
                };
                if let Some(val) = next_val {
                    if (val - self.value).abs() > 1e-5 {
                        self.emit_change(val);
                    }
                    self.emit_commit(val);
                    EventHandled::Handled
                } else {
                    EventHandled::Ignored
                }
            }
            _ => EventHandled::Ignored,
        }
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
        assert!(left < 0.0 && left > -RUBBER_BAND_RANGE_DP);
        let right = rubber_band_overscroll(300.0, 17.0, 223.0);
        assert!(right > 0.0 && right < RUBBER_BAND_RANGE_DP);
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
