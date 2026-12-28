//! Reusable `GlassPad` 2D `{ x, y }` slider with lifted `Knob` lens handle,
//! `uContent` refraction over optional custom fills, keyboard stepping, clamping,
//! and opaque fallback.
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
use crate::construction::IntoChildView;
use crate::decoration::{Border, BorderRadius, BoxDecoration, ClipBehavior, DecorationError};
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
    BackdropFilter, DecoratedBox, FocusHandle, LensContentCapture, SizedBox, Stack, Transform,
};
use std::rc::Rc;

const DEFAULT_PAD_WIDTH_DP: f32 = 220.0;
const DEFAULT_PAD_HEIGHT_DP: f32 = 160.0;
const MIN_PAD_DIM_DP: f32 = 48.0;
const DEFAULT_CORNER_RADIUS_DP: f32 = 16.0;
const DEFAULT_STEP: f32 = 0.05;
const HANDLE_REST_SIZE_DP: f32 = 24.0;
const HANDLE_LIFTED_SIZE_DP: f32 = 36.0;
const HANDLE_EDGE_INSET_DP: f32 = 14.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct GlassPadState {
    pressed: bool,
    focused: bool,
    last_emitted: Option<(f32, f32)>,
}

#[inline]
fn sanitize_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.5
    }
}

/// Maps pointer coordinates inside `size` to clamped `[0.0, 1.0]` `(x, y)` coordinates.
pub(crate) fn pad_point_to_values(local: Point, size: Size) -> (f32, f32) {
    let inset = HANDLE_EDGE_INSET_DP
        .min(size.width * 0.25)
        .min(size.height * 0.25);
    let usable_w = (size.width - 2.0 * inset).max(1.0);
    let usable_h = (size.height - 2.0 * inset).max(1.0);
    let x = ((local.x - inset) / usable_w).clamp(0.0, 1.0);
    let y = ((local.y - inset) / usable_h).clamp(0.0, 1.0);
    (x, y)
}

/// Maps normalized `[0.0, 1.0]` `(x, y)` coordinates to the handle center inside `size`.
pub(crate) fn pad_values_to_center(x: f32, y: f32, size: Size) -> Point {
    let inset = HANDLE_EDGE_INSET_DP
        .min(size.width * 0.25)
        .min(size.height * 0.25);
    let usable_w = (size.width - 2.0 * inset).max(1.0);
    let usable_h = (size.height - 2.0 * inset).max(1.0);
    Point::new(
        inset + sanitize_unit(x) * usable_w,
        inset + sanitize_unit(y) * usable_h,
    )
}

/// Caller-controlled 2D Liquid Glass pad (`x, y` in `[0.0..=1.0]`) with lifted `Knob`
/// handle lens, `uContent` refraction over optional custom fills, keyboard navigation,
/// and opaque fallback.
#[derive(Clone)]
pub struct GlassPad {
    x: f32,
    y: f32,
    size: Size,
    corner_radius: f32,
    fill: Option<Paint>,
    step: f32,
    style: GlassStyle,
    glass_enabled: bool,
    disabled: bool,
    preview_lifted: bool,
    focus_handle: Option<FocusHandle>,
    pointer_kind: PointerKind,
    opaque_fill: Option<Color>,
    opaque_border: Option<Border>,
    on_change: Option<Rc<dyn Fn(f32, f32)>>,
    on_commit: Option<Rc<dyn Fn(f32, f32)>>,
}

impl GlassPad {
    /// Creates a caller-controlled `GlassPad` at `(x, y)` clamped to `[0.0, 1.0]`.
    pub fn new(x: f32, y: f32) -> Self {
        Self {
            x: sanitize_unit(x),
            y: sanitize_unit(y),
            size: Size::new(DEFAULT_PAD_WIDTH_DP, DEFAULT_PAD_HEIGHT_DP),
            corner_radius: DEFAULT_CORNER_RADIUS_DP,
            fill: None,
            step: DEFAULT_STEP,
            style: GlassStyle::regular().dark(true),
            glass_enabled: true,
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

    /// Emits `(x, y)` updates during drag or keyboard stepping.
    pub fn on_change(mut self, callback: impl Fn(f32, f32) + 'static) -> Self {
        self.on_change = Some(Rc::new(callback));
        self
    }

    /// Emits final `(x, y)` on pointer release or keyboard stepping.
    pub fn on_commit(mut self, callback: impl Fn(f32, f32) + 'static) -> Self {
        self.on_commit = Some(Rc::new(callback));
        self
    }

    pub fn size(mut self, size: Size) -> Result<Self, crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar("GlassPad.width", size.width)?;
        crate::layout::configuration::validate_scalar("GlassPad.height", size.height)?;
        self.size = Size::new(
            size.width.max(MIN_PAD_DIM_DP),
            size.height.max(MIN_PAD_DIM_DP),
        );
        Ok(self)
    }

    pub fn width(mut self, width: f32) -> Result<Self, crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar("GlassPad.width", width)?;
        self.size.width = width.max(MIN_PAD_DIM_DP);
        Ok(self)
    }

    pub fn height(mut self, height: f32) -> Result<Self, crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar("GlassPad.height", height)?;
        self.size.height = height.max(MIN_PAD_DIM_DP);
        Ok(self)
    }

    pub fn corner_radius(mut self, radius: f32) -> Result<Self, DecorationError> {
        if !radius.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "GlassPad.corner_radius",
            });
        }
        if radius < 0.0 {
            return Err(DecorationError::Negative {
                field: "GlassPad.corner_radius",
            });
        }
        self.corner_radius = radius;
        Ok(self)
    }

    /// Sets an optional custom `Paint` fill (e.g. a `LinearGradient` or solid color) inside the pad.
    pub fn fill(mut self, paint: Paint) -> Result<Self, DecorationError> {
        let _ = BoxDecoration::new().try_paint(paint)?;
        self.fill = Some(paint);
        Ok(self)
    }

    /// Sets keyboard stepping increment in `[0.0, 1.0]` (`step > 0.0`, finite).
    pub fn step(mut self, step: f32) -> Result<Self, crate::LayoutConfigError> {
        if !step.is_finite() || step <= 0.0 {
            return Err(crate::LayoutConfigError {
                field: "GlassPad.step",
                value: step,
            });
        }
        self.step = step.min(1.0);
        Ok(self)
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

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Forces the handle into its lifted `Knob` lens state (useful for previews and GPU tests).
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
        crate::theme::validate_color("GlassPad.opaque_fill", color)?;
        self.opaque_fill = Some(color);
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.opaque_border = Some(border);
        self
    }
}

impl Component for GlassPad {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(GlassPadState::default);
        cx.track(&state);
        let cur = *state.read();

        let size = self.size;
        let (disp_x, disp_y) = if cur.pressed {
            cur.last_emitted.unwrap_or((self.x, self.y))
        } else {
            (self.x, self.y)
        };
        let center = pad_values_to_center(disp_x, disp_y, size);
        let lifted = !self.disabled && (cur.pressed || self.preview_lifted);

        let dark = self.style.is_dark();
        let glass_enabled = self.glass_enabled && self.style.enabled;
        let lens_cfg = LensConfig {
            lifted_material: GlassMaterial::Knob,
            dark,
            rest_size: Size::new(HANDLE_REST_SIZE_DP, HANDLE_REST_SIZE_DP),
            lifted_size: Size::new(HANDLE_LIFTED_SIZE_DP, HANDLE_LIFTED_SIZE_DP),
            rest_radius: HANDLE_REST_SIZE_DP * 0.5,
            lifted_radius: HANDLE_LIFTED_SIZE_DP * 0.5,
            ..LensConfig::default()
        };
        let lens_out = Lens::use_motion(
            cx,
            lens_cfg,
            LensInput {
                lifted,
                target_center: center,
                pointer_kind: self.pointer_kind,
                acceleration: None,
            },
        );

        let theme = cx.theme();
        let focus_ring = theme.button.focus_ring;
        let radius = BorderRadius::all(self.corner_radius).expect("valid pad radius");

        let default_surface_fill = if glass_enabled {
            if dark {
                Paint::Solid(Color::from_srgb_u8(28, 34, 48, 172))
            } else {
                Paint::Solid(Color::from_srgb_u8(228, 234, 246, 184))
            }
        } else {
            Paint::Solid(
                self.opaque_fill
                    .or(self.style.fallback_fill)
                    .unwrap_or_else(|| default_opaque_fill(dark)),
            )
        };
        let pad_paint = self.fill.unwrap_or(default_surface_fill);
        let pad_border = if cur.focused {
            Border::all(focus_ring, 2.0).expect("valid focus ring")
        } else if glass_enabled {
            Border::all(
                if dark {
                    Color::from_srgb_u8(255, 255, 255, 42)
                } else {
                    Color::from_srgb_u8(20, 28, 44, 42)
                },
                1.0,
            )
            .expect("valid pad border")
        } else {
            self.opaque_border
                .or(self.style.fallback_border)
                .unwrap_or_else(|| default_opaque_border(dark))
        };

        let pad_box = DecoratedBox::new(
            BoxDecoration::new()
                .try_paint(pad_paint)
                .expect("validated pad fill")
                .border(pad_border)
                .border_radius(radius),
        )
        .clip_behavior(ClipBehavior::AntiAlias)
        .child(SizedBox::new(size).expect("valid pad size"));

        let handle_left = (lens_out.center.x - lens_out.size.width * 0.5)
            .clamp(0.0, (size.width - lens_out.size.width).max(0.0));
        let handle_top = (lens_out.center.y - lens_out.size.height * 0.5)
            .clamp(0.0, (size.height - lens_out.size.height).max(0.0));

        let content: View = if glass_enabled {
            let disc_alpha =
                (1.0 - lens_out.lift).max(0.0) * if self.disabled { 0.55 } else { 0.94 };
            let handle_disc = DecoratedBox::new(
                BoxDecoration::new()
                    .try_paint(Paint::Solid(Color::from_srgb(1.0, 1.0, 1.0, disc_alpha)))
                    .expect("valid handle disc fill")
                    .border_radius(BorderRadius::all(lens_out.corner_radius).unwrap_or_default()),
            )
            .child(SizedBox::new(lens_out.size).expect("valid handle size"));

            let handle_glass = BackdropFilter::from_spec(
                lens_out
                    .glass_spec(GlassMaterial::Knob, dark)
                    .tint(self.style.tint),
            )
            .border_radius(BorderRadius::all(lens_out.corner_radius).unwrap_or_default())
            .child(handle_disc);

            let handle_tf =
                Transform::scale_xy(lens_out.transform.scale_x, lens_out.transform.scale_y)
                    .and_then(|tf| {
                        tf.with_translate(
                            lens_out.transform.translate_x,
                            lens_out.transform.translate_y,
                        )
                    })
                    .unwrap_or_else(|_| Transform::identity())
                    .child(handle_glass);

            let positioned_handle =
                LoosePosition::new(Point::new(handle_left, handle_top)).child(handle_tf);

            LensContentCapture::new()
                .child(
                    SizedBox::new(size).expect("valid pad size").child(
                        Stack::new()
                            .push_child(pad_box)
                            .push_child(positioned_handle),
                    ),
                )
                .into_child_view()
        } else {
            let mut handle_fill = if self.disabled {
                theme.button.disabled.foreground
            } else {
                Color::from_srgb_u8(248, 250, 254, 255)
            };
            if self.disabled {
                handle_fill.a *= 0.65;
            }
            let handle_deco = BoxDecoration::new()
                .try_paint(Paint::Solid(handle_fill))
                .expect("valid opaque handle fill")
                .border(default_opaque_border(dark))
                .border_radius(BorderRadius::all(lens_out.corner_radius).unwrap_or_default());
            let positioned_handle = LoosePosition::new(Point::new(handle_left, handle_top)).child(
                DecoratedBox::new(handle_deco)
                    .child(SizedBox::new(lens_out.size).expect("valid handle size")),
            );
            SizedBox::new(size)
                .expect("valid pad size")
                .child(
                    Stack::new()
                        .push_child(pad_box)
                        .push_child(positioned_handle),
                )
                .into_child_view()
        };

        View::new(
            GlassPadInteractive {
                state,
                x: self.x,
                y: self.y,
                step: self.step,
                disabled: self.disabled,
                focus_handle: self.focus_handle,
                on_change: self.on_change.clone(),
                on_commit: self.on_commit.clone(),
            },
            vec![content],
            None,
        )
    }
}

struct GlassPadInteractive {
    state: Signal<GlassPadState>,
    x: f32,
    y: f32,
    step: f32,
    disabled: bool,
    focus_handle: Option<FocusHandle>,
    on_change: Option<Rc<dyn Fn(f32, f32)>>,
    on_commit: Option<Rc<dyn Fn(f32, f32)>>,
}

impl GlassPadInteractive {
    fn emit_change(&self, x: f32, y: f32) {
        if let Some(cb) = &self.on_change {
            cb(x, y);
        }
    }

    fn emit_commit(&self, x: f32, y: f32) {
        if let Some(cb) = &self.on_commit {
            cb(x, y);
        }
    }
}

impl AnyView for GlassPadInteractive {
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
                let local = Point::new(
                    pointer.position.x - rect.min.x,
                    pointer.position.y - rect.min.y,
                );
                match pointer.phase {
                    PointerPhase::Down
                        if pointer.button == PointerButton::Left
                            && rect.contains(pointer.position) =>
                    {
                        let (nx, ny) = pad_point_to_values(local, rect.size());
                        next.pressed = true;
                        next.last_emitted = Some((nx, ny));
                        ctx.capture_pointer(pointer.pointer_id);
                        ctx.request_focus_from_pointer();
                        self.state.set(next);
                        if (nx - self.x).abs() > 1e-5 || (ny - self.y).abs() > 1e-5 {
                            self.emit_change(nx, ny);
                        }
                        EventHandled::Handled
                    }
                    PointerPhase::Move if next.pressed => {
                        let (nx, ny) = pad_point_to_values(local, rect.size());
                        let prev = next.last_emitted.unwrap_or((self.x, self.y));
                        next.last_emitted = Some((nx, ny));
                        self.state.set(next);
                        if (nx - prev.0).abs() > 1e-5 || (ny - prev.1).abs() > 1e-5 {
                            self.emit_change(nx, ny);
                        }
                        EventHandled::Handled
                    }
                    PointerPhase::Up if next.pressed => {
                        let (nx, ny) = pad_point_to_values(local, rect.size());
                        next.pressed = false;
                        next.last_emitted = None;
                        ctx.release_pointer(pointer.pointer_id);
                        self.state.set(next);
                        self.emit_commit(nx, ny);
                        EventHandled::Handled
                    }
                    PointerPhase::Cancel if next.pressed => {
                        next.pressed = false;
                        next.last_emitted = None;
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
                let (mut nx, mut ny) = (self.x, self.y);
                let handled = match key {
                    Key::ArrowLeft => {
                        nx = (nx - self.step).clamp(0.0, 1.0);
                        true
                    }
                    Key::ArrowRight => {
                        nx = (nx + self.step).clamp(0.0, 1.0);
                        true
                    }
                    Key::ArrowUp => {
                        ny = (ny - self.step).clamp(0.0, 1.0);
                        true
                    }
                    Key::ArrowDown => {
                        ny = (ny + self.step).clamp(0.0, 1.0);
                        true
                    }
                    Key::PageUp => {
                        ny = (ny - 2.0 * self.step).clamp(0.0, 1.0);
                        true
                    }
                    Key::PageDown => {
                        ny = (ny + 2.0 * self.step).clamp(0.0, 1.0);
                        true
                    }
                    Key::Home => {
                        nx = 0.0;
                        ny = 0.0;
                        true
                    }
                    Key::End => {
                        nx = 1.0;
                        ny = 1.0;
                        true
                    }
                    _ => false,
                };
                if handled {
                    if (nx - self.x).abs() > 1e-5 || (ny - self.y).abs() > 1e-5 {
                        self.emit_change(nx, ny);
                    }
                    self.emit_commit(nx, ny);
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
    fn pad_point_mapping_clamps_to_unit_square() {
        let size = Size::new(220.0, 160.0);
        assert_eq!(
            pad_point_to_values(Point::new(-50.0, -50.0), size),
            (0.0, 0.0)
        );
        assert_eq!(
            pad_point_to_values(Point::new(500.0, 500.0), size),
            (1.0, 1.0)
        );
        let (mx, my) = pad_point_to_values(Point::new(110.0, 80.0), size);
        assert!((mx - 0.5).abs() < 1e-4);
        assert!((my - 0.5).abs() < 1e-4);
    }

    #[test]
    fn pad_builders_validate_inputs() {
        assert!(GlassPad::new(0.5, 0.5).width(f32::NAN).is_err());
        assert!(GlassPad::new(0.5, 0.5).height(-10.0).is_err());
        assert!(GlassPad::new(0.5, 0.5).corner_radius(-1.0).is_err());
        assert!(GlassPad::new(0.5, 0.5).step(0.0).is_err());
        assert!(
            GlassPad::new(0.5, 0.5)
                .opaque_fill(Color {
                    r: 0.0,
                    g: f32::NAN,
                    b: 0.0,
                    a: 1.0
                })
                .is_err()
        );
    }
}
