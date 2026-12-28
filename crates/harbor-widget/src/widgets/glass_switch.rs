//! Reusable `GlassSwitch` toggle with sliding color track strip, draggable thumb
//! lifting into `Knob` lens with `uContent` refraction, click-toggle + drag-threshold
//! commit, keyboard accessibility, and opaque fallback.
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
use crate::decoration::{Border, BorderRadius, BoxDecoration, ClipBehavior};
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
use crate::widgets::drag_recognizer::DEFAULT_DRAG_THRESHOLD_DP;
use crate::widgets::glass_surface::{LoosePosition, default_opaque_border, default_opaque_fill};
use crate::widgets::{
    BackdropFilter, DecoratedBox, FocusHandle, LensContentCapture, SizedBox, Stack, Transform,
};
use std::rc::Rc;

const DEFAULT_WIDTH_DP: f32 = 58.0;
const DEFAULT_HEIGHT_DP: f32 = 32.0;
const MIN_WIDTH_DP: f32 = 36.0;
const MIN_HEIGHT_DP: f32 = 22.0;
const KNOB_TRACK_INSET_DP: f32 = 3.0;
const KNOB_RUBBER_BAND_DP: f32 = 18.0;

#[derive(Clone, Copy, Debug, PartialEq)]
struct GlassSwitchState {
    pressed: bool,
    focused: bool,
    dragged: bool,
    press_origin_x: f32,
    drag_local_x: Option<f32>,
}

impl Default for GlassSwitchState {
    fn default() -> Self {
        Self {
            pressed: false,
            focused: false,
            dragged: false,
            press_origin_x: 0.0,
            drag_local_x: None,
        }
    }
}

/// Computes the resting circular knob `(diameter, diameter)` for a switch of `width × height`.
pub(crate) fn switch_rest_knob_size(width: f32, height: f32) -> Size {
    let d = (height - 2.0 * KNOB_TRACK_INSET_DP)
        .max(16.0)
        .min(width * 0.62);
    Size::new(d, d)
}

/// Computes `(off_center_x, on_center_x)` for the resting knob inside `width × height`.
pub(crate) fn switch_knob_centers(width: f32, height: f32) -> (f32, f32) {
    let rest = switch_rest_knob_size(width, height);
    let off_cx = KNOB_TRACK_INSET_DP + rest.width * 0.5;
    let on_cx = (width - KNOB_TRACK_INSET_DP - rest.width * 0.5).max(off_cx);
    (off_cx, on_cx)
}

/// Caller-controlled Liquid Glass toggle switch with sliding track fill,
/// drag-lifted `Knob` lens with `uContent` refraction, click-toggle + drag-threshold
/// commit, keyboard support (`Space`/`Enter`/`ArrowLeft`/`ArrowRight`), and opaque fallback.
#[derive(Clone)]
pub struct GlassSwitch {
    checked: bool,
    style: GlassStyle,
    glass_enabled: bool,
    width: f32,
    height: f32,
    active_color: Color,
    inactive_color: Option<Color>,
    disabled: bool,
    preview_lifted: bool,
    focus_handle: Option<FocusHandle>,
    pointer_kind: PointerKind,
    opaque_fill: Option<Color>,
    opaque_border: Option<Border>,
    on_change: Option<Rc<dyn Fn(bool)>>,
}

impl GlassSwitch {
    /// Creates a caller-controlled `GlassSwitch` with initial state `checked`.
    pub fn new(checked: bool) -> Self {
        Self {
            checked,
            style: GlassStyle::regular().dark(true),
            glass_enabled: true,
            width: DEFAULT_WIDTH_DP,
            height: DEFAULT_HEIGHT_DP,
            active_color: Color::from_srgb_u8(52, 199, 89, 255),
            inactive_color: None,
            disabled: false,
            preview_lifted: false,
            focus_handle: None,
            pointer_kind: PointerKind::Mouse,
            opaque_fill: None,
            opaque_border: None,
            on_change: None,
        }
    }

    /// Emits toggle intent when clicked, dragged past threshold and released, or toggled by keyboard.
    pub fn on_change(mut self, callback: impl Fn(bool) + 'static) -> Self {
        self.on_change = Some(Rc::new(callback));
        self
    }

    /// Sets the semantic [`GlassStyle`].
    pub const fn glass_style(mut self, style: GlassStyle) -> Self {
        self.style = style;
        self
    }

    /// Enables or disables glass rendering (`false` emits `0` glass primitives).
    pub const fn glass_enabled(mut self, enabled: bool) -> Self {
        self.glass_enabled = enabled;
        self
    }

    /// Sets switch width in logical dp (clamped to `>= 36.0`).
    pub fn width(mut self, width: f32) -> Result<Self, crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar("GlassSwitch.width", width)?;
        self.width = width.max(MIN_WIDTH_DP);
        Ok(self)
    }

    /// Sets switch height in logical dp (clamped to `>= 22.0`).
    pub fn height(mut self, height: f32) -> Result<Self, crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar("GlassSwitch.height", height)?;
        self.height = height.max(MIN_HEIGHT_DP);
        Ok(self)
    }

    /// Sets the track fill color when checked.
    pub fn active_color(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassSwitch.active_color", color)?;
        self.active_color = color;
        Ok(self)
    }

    /// Sets the track fill color when unchecked.
    pub fn inactive_color(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassSwitch.inactive_color", color)?;
        self.inactive_color = Some(color);
        Ok(self)
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Forces the knob into its lifted `Knob` lens state (useful for previews and GPU tests).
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
        crate::theme::validate_color("GlassSwitch.opaque_fill", color)?;
        self.opaque_fill = Some(color);
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.opaque_border = Some(border);
        self
    }
}

impl Component for GlassSwitch {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(GlassSwitchState::default);
        cx.track(&state);
        let cur = *state.read();

        let width = self.width;
        let height = self.height;
        let rest_size = switch_rest_knob_size(width, height);
        let (off_cx, on_cx) = switch_knob_centers(width, height);
        let lifted_d = (rest_size.width + 6.0).min(height).min(width);
        let lifted_w = lifted_d;
        let lifted_h = lifted_d;

        let target_cx = if let Some(local_x) = cur.drag_local_x {
            band(local_x, off_cx, on_cx, KNOB_RUBBER_BAND_DP)
        } else if self.checked {
            on_cx
        } else {
            off_cx
        };
        let drag_ratio = if on_cx > off_cx {
            ((target_cx - off_cx) / (on_cx - off_cx)).clamp(0.0, 1.0)
        } else if self.checked {
            1.0
        } else {
            0.0
        };

        let fill_target = if cur.drag_local_x.is_some() {
            drag_ratio
        } else if self.checked {
            1.0
        } else {
            0.0
        };
        let fill_anim = cx.use_animated_f32(
            fill_target,
            TransitionSpec::spring(SpringSpec::from_response_damping(0.24, 0.85)),
        );
        let fill_progress = fill_anim.value().clamp(0.0, 1.0);

        let dark = self.style.is_dark();
        let glass_enabled = self.glass_enabled && self.style.enabled;
        let lifted = !self.disabled && (cur.pressed || self.preview_lifted);
        let lens_cfg = LensConfig {
            lifted_material: GlassMaterial::Knob,
            dark,
            rest_size,
            lifted_size: Size::new(lifted_w, lifted_h),
            rest_radius: rest_size.height * 0.5,
            lifted_radius: lifted_h * 0.5,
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
        let track_radius = BorderRadius::all(height * 0.5).expect("valid track radius");

        let mut inactive_track = self.inactive_color.unwrap_or_else(|| {
            if dark {
                Color::from_srgb_u8(120, 126, 138, 96)
            } else {
                Color::from_srgb_u8(142, 150, 166, 92)
            }
        });
        let mut active_track = self.active_color;
        if self.disabled {
            inactive_track.a *= 0.45;
            active_track.a *= 0.45;
        }

        let fill_min_w = (rest_size.width + 4.0).min(width);
        let fill_w = (fill_min_w + (width - fill_min_w) * fill_progress).clamp(0.0, width);
        let active_strip = if fill_progress > 0.005 {
            let mut strip_color = active_track;
            strip_color.a *= fill_progress;
            Some(
                DecoratedBox::new(
                    BoxDecoration::new()
                        .try_paint(Paint::Solid(strip_color))
                        .expect("valid active track color")
                        .border_radius(track_radius),
                )
                .child(SizedBox::new(Size::new(fill_w, height)).expect("valid strip size"))
                .into_child_view(),
            )
        } else {
            None
        };

        let mut track_stack = Stack::new().push_child(
            DecoratedBox::new(
                BoxDecoration::new()
                    .try_paint(Paint::Solid(if glass_enabled {
                        inactive_track
                    } else {
                        self.opaque_fill
                            .or(self.style.fallback_fill)
                            .unwrap_or_else(|| default_opaque_fill(dark))
                    }))
                    .expect("valid inactive track color")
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
            .clip_behavior(ClipBehavior::AntiAlias)
            .child(SizedBox::new(Size::new(width, height)).expect("valid track size")),
        );
        if let Some(strip) = active_strip {
            track_stack = track_stack.push_child(
                DecoratedBox::new(BoxDecoration::new().border_radius(track_radius))
                    .clip_behavior(ClipBehavior::AntiAlias)
                    .child(
                        SizedBox::new(Size::new(width, height))
                            .expect("valid clip size")
                            .child(LoosePosition::new(Point::ZERO).child(strip)),
                    ),
            );
        }
        let track_view = track_stack.into_child_view();

        let knob_left = (lens_out.center.x - lens_out.size.width * 0.5).max(0.0);
        let knob_top = (lens_out.center.y - lens_out.size.height * 0.5).max(0.0);

        let switch_layers: View = if glass_enabled {
            let disc_alpha =
                (1.0 - lens_out.lift).max(0.0) * if self.disabled { 0.55 } else { 0.94 };
            let knob_disc = DecoratedBox::new(
                BoxDecoration::new()
                    .try_paint(Paint::Solid(Color::from_srgb(1.0, 1.0, 1.0, disc_alpha)))
                    .expect("valid knob disc fill")
                    .border_radius(BorderRadius::all(lens_out.corner_radius).unwrap_or_default()),
            )
            .child(SizedBox::new(lens_out.size).expect("valid knob size"));

            let knob_glass = BackdropFilter::from_spec(
                lens_out
                    .glass_spec(GlassMaterial::Knob, dark)
                    .tint(self.style.tint),
            )
            .border_radius(BorderRadius::all(lens_out.corner_radius).unwrap_or_default())
            .child(knob_disc);

            let knob_tf =
                Transform::scale_xy(lens_out.transform.scale_x, lens_out.transform.scale_y)
                    .and_then(|tf| {
                        tf.with_translate(
                            lens_out.transform.translate_x,
                            lens_out.transform.translate_y,
                        )
                    })
                    .unwrap_or_else(|_| Transform::identity())
                    .child(knob_glass);

            let positioned_knob =
                LoosePosition::new(Point::new(knob_left, knob_top)).child(knob_tf);

            LensContentCapture::new()
                .child(
                    SizedBox::new(Size::new(width, height))
                        .expect("valid switch size")
                        .child(
                            Stack::new()
                                .push_child(track_view)
                                .push_child(positioned_knob),
                        ),
                )
                .into_child_view()
        } else {
            let mut knob_fill = if self.disabled {
                theme.button.disabled.foreground
            } else {
                Color::from_srgb_u8(248, 250, 254, 255)
            };
            if self.disabled {
                knob_fill.a *= 0.65;
            }
            let knob_deco = BoxDecoration::new()
                .try_paint(Paint::Solid(knob_fill))
                .expect("valid opaque knob fill")
                .border(default_opaque_border(dark))
                .border_radius(BorderRadius::all(lens_out.corner_radius).unwrap_or_default());
            let positioned_knob = LoosePosition::new(Point::new(knob_left, knob_top)).child(
                DecoratedBox::new(knob_deco)
                    .child(SizedBox::new(lens_out.size).expect("valid knob size")),
            );
            SizedBox::new(Size::new(width, height))
                .expect("valid switch size")
                .child(
                    Stack::new()
                        .push_child(track_view)
                        .push_child(positioned_knob),
                )
                .into_child_view()
        };

        View::new(
            GlassSwitchInteractive {
                state,
                checked: self.checked,
                disabled: self.disabled,
                focus_handle: self.focus_handle,
                on_change: self.on_change.clone(),
            },
            vec![switch_layers],
            None,
        )
    }
}

struct GlassSwitchInteractive {
    state: Signal<GlassSwitchState>,
    checked: bool,
    disabled: bool,
    focus_handle: Option<FocusHandle>,
    on_change: Option<Rc<dyn Fn(bool)>>,
}

impl GlassSwitchInteractive {
    fn emit(&self, next_checked: bool) {
        if let Some(cb) = &self.on_change {
            cb(next_checked);
        }
    }
}

impl AnyView for GlassSwitchInteractive {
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
                match pointer.phase {
                    PointerPhase::Down
                        if pointer.button == PointerButton::Left
                            && rect.contains(pointer.position) =>
                    {
                        next.pressed = true;
                        next.dragged = false;
                        next.press_origin_x = local_x;
                        next.drag_local_x = Some(local_x);
                        ctx.capture_pointer(pointer.pointer_id);
                        ctx.request_focus_from_pointer();
                        self.state.set(next);
                        EventHandled::Handled
                    }
                    PointerPhase::Move if next.pressed => {
                        next.drag_local_x = Some(local_x);
                        if (local_x - next.press_origin_x).abs() >= DEFAULT_DRAG_THRESHOLD_DP {
                            next.dragged = true;
                        }
                        self.state.set(next);
                        EventHandled::Handled
                    }
                    PointerPhase::Up if next.pressed => {
                        let dragged = next.dragged;
                        next.pressed = false;
                        next.dragged = false;
                        next.drag_local_x = None;
                        ctx.release_pointer(pointer.pointer_id);
                        self.state.set(next);
                        if dragged {
                            let next_checked = local_x >= rect.size().width * 0.5;
                            if next_checked != self.checked {
                                self.emit(next_checked);
                            }
                        } else if rect.contains(pointer.position) {
                            self.emit(!self.checked);
                        }
                        EventHandled::Handled
                    }
                    PointerPhase::Cancel if next.pressed => {
                        next.pressed = false;
                        next.dragged = false;
                        next.drag_local_x = None;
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
            UiEvent::Keyboard(KeyboardEvent::KeyDown { key, .. }) => match key {
                Key::Space | Key::Enter | Key::NumpadEnter => {
                    self.emit(!self.checked);
                    EventHandled::Handled
                }
                Key::ArrowLeft => {
                    if self.checked {
                        self.emit(false);
                    }
                    EventHandled::Handled
                }
                Key::ArrowRight => {
                    if !self.checked {
                        self.emit(true);
                    }
                    EventHandled::Handled
                }
                _ => EventHandled::Ignored,
            },
            _ => EventHandled::Ignored,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_knob_geometry_stays_inside_track() {
        let size = switch_rest_knob_size(58.0, 32.0);
        assert_eq!(size, Size::new(26.0, 26.0));
        let (off_cx, on_cx) = switch_knob_centers(58.0, 32.0);
        assert!((off_cx - 16.0).abs() < 1e-4);
        assert!((on_cx - 42.0).abs() < 1e-4);
        assert!(off_cx < on_cx);
    }

    #[test]
    fn switch_builders_validate_scalars_and_colors() {
        assert!(GlassSwitch::new(false).width(f32::NAN).is_err());
        assert!(GlassSwitch::new(false).height(-4.0).is_err());
        assert!(
            GlassSwitch::new(false)
                .active_color(Color {
                    r: f32::NAN,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0
                })
                .is_err()
        );
        assert!(
            GlassSwitch::new(false)
                .opaque_fill(Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: f32::INFINITY
                })
                .is_err()
        );
    }
}
