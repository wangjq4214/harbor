//! Generic caller-controlled `Slider` widget styled via `Theme` / `ControlStyle`,
//! plus shared snapping, flick projection, rubber-banding, and interaction core.

use crate::animation::{Curve, SpringSpec, TransitionSpec, band};
use crate::construction::IntoChildView;
use crate::decoration::{Border, BorderRadius, BoxDecoration};
use crate::effects::CursorShape;
use crate::input::event::{Key, KeyboardEvent, PointerButton, PointerPhase, UiEvent};
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{BoxConstraints, LayoutConfigError, Point, Rect, Size};
use crate::paint::Paint;
use crate::scene::primitive::Color;
use crate::signal::Signal;
use crate::text::TextMetrics;
use crate::theme::{AppearanceError, ColorConfigError, ControlStyle};
use crate::view::{AnyView, BuildCx, Component, FocusMetadata, View};
use crate::widgets::stack::LoosePosition;
use crate::widgets::switch::focus_visible_from_event;
use crate::widgets::{
    DecoratedBox, FocusHandle, InteractionState, LayoutObserver, SizedBox, Stack,
};
use std::rc::Rc;
use std::time::{Duration, Instant};

const DEFAULT_HEIGHT_DP: f32 = 36.0;
const MIN_HEIGHT_DP: f32 = 24.0;
const DEFAULT_TRACK_HEIGHT_DP: f32 = 6.0;
const MIN_TRACK_HEIGHT_DP: f32 = 2.0;
const DEFAULT_TRACK_WIDTH_DP: f32 = 240.0;
pub(crate) const SLIDER_THUMB_REST_WIDTH_DP: f32 = 22.0;
pub(crate) const SLIDER_THUMB_REST_HEIGHT_DP: f32 = 22.0;
pub(crate) const SLIDER_RUBBER_BAND_RANGE_DP: f32 = 28.0;
const TICK_MAGNET_FRACTION: f32 = 0.04;
const FLICK_MIN_VELOCITY_DP_S: f32 = 120.0;
const FLICK_PROJECTION_SECS: f32 = 0.18;
const FLICK_MAX_TRAVEL_FRACTION: f32 = 0.45;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SliderState {
    pub pressed: bool,
    pub focused: bool,
    pub track_size: Size,
    pub overscroll_x: f32,
    pub last_local_x: f32,
    pub last_time: Option<Instant>,
    pub velocity_x: f32,
    pub drag_value: Option<f32>,
}

impl Default for SliderState {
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
    let half = SLIDER_THUMB_REST_WIDTH_DP * 0.5;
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
    band(local_x, min_x, max_x, SLIDER_RUBBER_BAND_RANGE_DP) - local_x.clamp(min_x, max_x)
}

pub(crate) fn slider_value_to_x(value: f32, min: f32, max: f32, min_x: f32, usable: f32) -> f32 {
    if max <= min {
        return min_x;
    }
    let frac = ((value - min) / (max - min)).clamp(0.0, 1.0);
    min_x + frac * usable
}

pub(crate) fn slider_x_to_raw_value(
    local_x: f32,
    min: f32,
    max: f32,
    min_x: f32,
    usable: f32,
) -> f32 {
    if max <= min {
        return min;
    }
    let frac = ((local_x - min_x) / usable).clamp(0.0, 1.0);
    min + frac * (max - min)
}

pub(crate) fn validate_slider_range(
    min_field: &'static str,
    max_field: &'static str,
    min: f32,
    max: f32,
) -> Result<(), LayoutConfigError> {
    if !min.is_finite() {
        return Err(LayoutConfigError {
            field: min_field,
            value: min,
        });
    }
    if !max.is_finite() || max <= min {
        return Err(LayoutConfigError {
            field: max_field,
            value: max,
        });
    }
    Ok(())
}

pub(crate) fn validate_slider_step(
    field: &'static str,
    step: f32,
) -> Result<(), LayoutConfigError> {
    if !step.is_finite() || step <= 0.0 {
        return Err(LayoutConfigError { field, value: step });
    }
    Ok(())
}

/// Caller-controlled slider widget styled via `Theme` / `ControlStyle` with zero
/// backdrop-glass dependency, supporting drag, flick coasting, ticks, and keyboard stepping.
#[derive(Clone)]
pub struct Slider {
    value: f32,
    min: f32,
    max: f32,
    step: Option<f32>,
    ticks: Vec<f32>,
    height: f32,
    track_height: f32,
    disabled: bool,
    style: Option<ControlStyle>,
    active_color: Option<Color>,
    inactive_color: Option<Color>,
    focus_handle: Option<FocusHandle>,
    on_change: Option<Rc<dyn Fn(f32)>>,
    on_commit: Option<Rc<dyn Fn(f32)>>,
}

impl Slider {
    /// Creates a caller-controlled `Slider` with default range `[0.0, 1.0]`.
    pub fn new(value: f32) -> Self {
        Self {
            value: if value.is_finite() { value } else { 0.0 },
            min: 0.0,
            max: 1.0,
            step: None,
            ticks: Vec::new(),
            height: DEFAULT_HEIGHT_DP,
            track_height: DEFAULT_TRACK_HEIGHT_DP,
            disabled: false,
            style: None,
            active_color: None,
            inactive_color: None,
            focus_handle: None,
            on_change: None,
            on_commit: None,
        }
    }

    pub fn on_change(mut self, callback: impl Fn(f32) + 'static) -> Self {
        self.on_change = Some(Rc::new(callback));
        self
    }

    pub fn on_commit(mut self, callback: impl Fn(f32) + 'static) -> Self {
        self.on_commit = Some(Rc::new(callback));
        self
    }

    pub fn range(mut self, min: f32, max: f32) -> Result<Self, LayoutConfigError> {
        validate_slider_range("Slider.min", "Slider.max", min, max)?;
        self.min = min;
        self.max = max;
        self.value = self.value.clamp(min, max);
        Ok(self)
    }

    pub fn step(mut self, step: f32) -> Result<Self, LayoutConfigError> {
        validate_slider_step("Slider.step", step)?;
        self.step = Some(step);
        Ok(self)
    }

    pub fn ticks(
        mut self,
        ticks: impl IntoIterator<Item = f32>,
    ) -> Result<Self, LayoutConfigError> {
        let mut out = Vec::new();
        for t in ticks {
            if !t.is_finite() {
                return Err(LayoutConfigError {
                    field: "Slider.ticks",
                    value: t,
                });
            }
            out.push(t);
        }
        out.sort_by(|a, b| a.total_cmp(b));
        self.ticks = out;
        Ok(self)
    }

    pub fn height(mut self, height: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("Slider.height", height)?;
        self.height = height.max(MIN_HEIGHT_DP);
        Ok(self)
    }

    pub fn track_height(mut self, track_height: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("Slider.track_height", track_height)?;
        self.track_height = track_height.max(MIN_TRACK_HEIGHT_DP);
        Ok(self)
    }

    pub fn active_color(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("Slider.active_color", color)?;
        self.active_color = Some(color);
        Ok(self)
    }

    pub fn inactive_color(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("Slider.inactive_color", color)?;
        self.inactive_color = Some(color);
        Ok(self)
    }

    pub fn style(mut self, style: ControlStyle) -> Result<Self, AppearanceError> {
        style.validate()?;
        self.style = Some(style);
        Ok(self)
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub const fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus_handle = Some(handle);
        self
    }
}

impl Component for Slider {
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

        let reduced_motion = cx.theme().reduced_motion;
        let thumb_spec = if cur.pressed || reduced_motion {
            TransitionSpec::tween(Duration::ZERO, Curve::Linear)
        } else {
            TransitionSpec::spring(SpringSpec::from_response_damping(0.22, 0.80))
        };
        let thumb_cx = cx.use_animated_f32(target_cx, thumb_spec).value();

        let style = self
            .style
            .clone()
            .unwrap_or_else(|| cx.theme().button.clone());
        let idle_colors = style.resolve_state(&InteractionState {
            disabled: self.disabled,
            focus_visible: cur.focused,
            ..Default::default()
        });
        let active_colors = style.resolve_state(&InteractionState {
            disabled: self.disabled,
            pressed: cur.pressed,
            selected: true,
            focus_visible: cur.focused,
            ..Default::default()
        });

        let mut inactive_color = self.inactive_color.unwrap_or(idle_colors.background);
        let mut active_color = self.active_color.unwrap_or(active_colors.background);
        if self.disabled {
            inactive_color.a *= 0.65;
            active_color.a *= 0.65;
        }

        let track_radius = BorderRadius::all(track_h * 0.5).expect("valid track radius");
        let track_top = ((height - track_h) * 0.5).max(0.0);
        let fill_width = thumb_cx.clamp(0.0, track_w);

        let track_border = if cur.focused {
            Border::all(style.focus_ring, 2.0).expect("valid focus ring")
        } else {
            Border::all(idle_colors.border, style.border_width.max(1.0))
                .expect("valid track border")
        };

        let mut stack = Stack::new()
            .push_child(
                LoosePosition::new(Point::new(0.0, track_top)).child(
                    DecoratedBox::new(
                        BoxDecoration::new()
                            .try_paint(Paint::Solid(inactive_color))
                            .expect("valid inactive track color")
                            .border(track_border)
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
                            .expect("valid active track color")
                            .border_radius(track_radius),
                    )
                    .child(SizedBox::new(Size::new(fill_width, track_h)).expect("valid fill size")),
                ),
            );

        for &tick in &self.ticks {
            let tick_x = slider_value_to_x(tick, self.min, self.max, min_x, usable_w);
            let tick_color = if tick <= clamped_val {
                active_colors.foreground
            } else {
                idle_colors.foreground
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
            stack = stack.push_child(dot);
        }

        let thumb_size = Size::new(SLIDER_THUMB_REST_WIDTH_DP, SLIDER_THUMB_REST_HEIGHT_DP);
        let thumb_left = (thumb_cx - thumb_size.width * 0.5).max(0.0);
        let thumb_top = (height * 0.5 - thumb_size.height * 0.5).max(0.0);
        let thumb_border_color = if cur.focused {
            style.focus_ring
        } else {
            active_colors.border
        };
        let thumb = LoosePosition::new(Point::new(thumb_left, thumb_top)).child(
            DecoratedBox::new(
                BoxDecoration::new()
                    .try_paint(Paint::Solid(active_colors.foreground))
                    .expect("valid thumb fill")
                    .border(Border::all(thumb_border_color, 1.5).expect("valid thumb border"))
                    .border_radius(
                        BorderRadius::all(thumb_size.height * 0.5).expect("valid thumb radius"),
                    ),
            )
            .child(SizedBox::new(thumb_size).expect("valid thumb size")),
        );
        stack = stack.push_child(thumb);

        let st_layout = state.clone();
        let observed = LayoutObserver::new(move |rect| {
            let mut next = *st_layout.read();
            if next.track_size != rect.size() {
                next.track_size = rect.size();
                st_layout.set(next);
            }
        })
        .child(
            SizedBox::height(height)
                .expect("valid slider height")
                .child(stack),
        );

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

pub(crate) struct SliderInteractive {
    pub state: Signal<SliderState>,
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub step: Option<f32>,
    pub ticks: Vec<f32>,
    pub disabled: bool,
    pub focus_handle: Option<FocusHandle>,
    pub on_change: Option<Rc<dyn Fn(f32)>>,
    pub on_commit: Option<Rc<dyn Fn(f32)>>,
}

impl SliderInteractive {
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

impl AnyView for SliderInteractive {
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

    fn hit_test(&self, point: Point, rect: Rect) -> bool {
        rect.contains(point)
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
                        let raw =
                            slider_x_to_raw_value(local_x, self.min, self.max, min_x, usable_w);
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

                        let raw =
                            slider_x_to_raw_value(local_x, self.min, self.max, min_x, usable_w);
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
                let focused = focus_visible_from_event(focus_event);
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
        assert_eq!(snap_slider_value(52.5, 0.0, 100.0, None, &ticks), 50.0);
        assert!((snap_slider_value(36.0, 0.0, 100.0, None, &ticks) - 36.0).abs() < 1e-5);
        assert_eq!(snap_slider_value(37.0, 0.0, 100.0, Some(5.0), &[]), 35.0);
        assert_eq!(snap_slider_value(-10.0, 0.0, 100.0, None, &[]), 0.0);
        assert_eq!(snap_slider_value(150.0, 0.0, 100.0, None, &[]), 100.0);
    }

    #[test]
    fn project_flick_value_coasts_past_release_and_snaps() {
        let ticks = [0.0, 25.0, 50.0, 75.0, 100.0];
        assert_eq!(
            project_flick_value(40.0, 60.0, 200.0, 0.0, 100.0, None, &ticks),
            40.0
        );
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
        assert!(Slider::new(0.5).range(10.0, 10.0).is_err());
        assert!(Slider::new(0.5).range(10.0, 5.0).is_err());
        assert!(Slider::new(0.5).range(f32::NAN, 5.0).is_err());
        assert!(Slider::new(0.5).step(0.0).is_err());
        assert!(Slider::new(0.5).step(-1.0).is_err());
        assert!(Slider::new(0.5).height(f32::INFINITY).is_err());
        assert!(
            Slider::new(0.5)
                .active_color(Color {
                    r: f32::NAN,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                })
                .is_err()
        );
    }
}
