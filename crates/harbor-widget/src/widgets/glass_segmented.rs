//! Reusable `GlassSegmentedControl` with drag-lifted `Lens`, `uContent` label
//! magnification + chromatic fringe, `Drift` velocity stretch, end-of-bar
//! rubber-banding (`band`), keyboard navigation, and opaque fallback.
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
use crate::animation::band;
use crate::construction::IntoChildView;
use crate::decoration::{Border, BorderRadius, BoxDecoration};
use crate::effects::CursorShape;
use crate::glass::{GlassMaterial, Lens, LensConfig, LensInput, PointerKind};
use crate::input::event::{FocusEvent, Key, KeyboardEvent, PointerButton, PointerPhase, UiEvent};
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{Alignment2D, BoxConstraints, CrossAxisAlignment, Point, Rect, Size};
use crate::paint::Paint;
use crate::scene::primitive::Color;
use crate::signal::Signal;
use crate::text::TextMetrics;
use crate::theme::ColorConfigError;
use crate::view::{AnyView, BuildCx, Component, FocusMetadata, View};
use crate::widgets::glass_surface::{
    LoosePosition, default_opaque_border, default_opaque_fill, tone_foreground,
    tone_muted_foreground,
};
use crate::widgets::{
    Align, BackdropFilter, DecoratedBox, Expanded, FocusHandle, LayoutObserver, LensContentCapture,
    Padding, Row, SizedBox, Stack, TextLabel, Transform,
};
use std::rc::Rc;

const TRACK_PADDING_DP: f32 = 4.0;
const RUBBER_BAND_RANGE_DP: f32 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LensBarInteractionState {
    pub pressed: bool,
    pub focused: bool,
    pub drag_local_x: Option<f32>,
    pub track_size: Size,
}

impl Default for LensBarInteractionState {
    fn default() -> Self {
        Self {
            pressed: false,
            focused: false,
            drag_local_x: None,
            track_size: Size::ZERO,
        }
    }
}

/// Computes the horizontal center of slot `index` inside a bar of `track_width`.
pub(crate) fn slot_center_x(track_width: f32, count: usize, index: usize) -> f32 {
    if count == 0 {
        return track_width * 0.5;
    }
    let inner_w = (track_width - 2.0 * TRACK_PADDING_DP).max(1.0);
    let slot_w = inner_w / count as f32;
    TRACK_PADDING_DP + slot_w * (index.min(count - 1) as f32 + 0.5)
}

/// Applies end-of-bar rubber-banding (`band`) to a local pointer X coordinate.
pub(crate) fn rubber_band_center_x(track_width: f32, count: usize, local_x: f32) -> f32 {
    if count <= 1 {
        return track_width * 0.5;
    }
    let first = slot_center_x(track_width, count, 0);
    let last = slot_center_x(track_width, count, count - 1);
    band(local_x, first, last, RUBBER_BAND_RANGE_DP)
}

/// Resolves the clamped slot index for a local pointer X coordinate.
pub(crate) fn slot_index_for_x(track_width: f32, count: usize, local_x: f32) -> usize {
    if count <= 1 {
        return 0;
    }
    let inner_w = (track_width - 2.0 * TRACK_PADDING_DP).max(1.0);
    let slot_w = inner_w / count as f32;
    let rel = (local_x - TRACK_PADDING_DP).clamp(0.0, inner_w - 0.001);
    ((rel / slot_w).floor() as usize).min(count - 1)
}

/// Caller-controlled Liquid Glass segmented control with drag-lifted `Lens`,
/// `uContent` label refraction/fringe, end-of-bar rubber-banding, keyboard
/// navigation (`ArrowLeft`/`ArrowRight`/`Home`/`End`), and opaque fallback.
#[derive(Clone)]
pub struct GlassSegmentedControl {
    choices: Vec<(String, String)>,
    selected: String,
    style: GlassStyle,
    glass_enabled: bool,
    height: f32,
    disabled: bool,
    preview_lifted: bool,
    focus_handle: Option<FocusHandle>,
    pointer_kind: PointerKind,
    opaque_fill: Option<Color>,
    opaque_border: Option<Border>,
    on_change: Option<Rc<dyn Fn(String)>>,
}

impl GlassSegmentedControl {
    /// Creates a `GlassSegmentedControl` from `(value, label)` pairs and the active `selected` value.
    pub fn new(choices: impl IntoIterator<Item = (String, String)>, selected: String) -> Self {
        let mut unique = Vec::new();
        for (value, label) in choices {
            if !unique.iter().any(|(existing, _)| existing == &value) {
                unique.push((value, label));
            }
        }
        Self {
            choices: unique,
            selected,
            style: GlassStyle::regular().dark(true),
            glass_enabled: true,
            height: 40.0,
            disabled: false,
            preview_lifted: false,
            focus_handle: None,
            pointer_kind: PointerKind::Mouse,
            opaque_fill: None,
            opaque_border: None,
            on_change: None,
        }
    }

    /// Emits selection intent when the user clicks, drags and releases, or navigates by keyboard.
    pub fn on_change(mut self, callback: impl Fn(String) + 'static) -> Self {
        self.on_change = Some(Rc::new(callback));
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
        crate::layout::configuration::validate_scalar("GlassSegmentedControl.height", height)?;
        self.height = height.max(24.0);
        Ok(self)
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Forces the active pill into its lifted `Lens` state (useful for previews and GPU tests).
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
        crate::theme::validate_color("GlassSegmentedControl.opaque_fill", color)?;
        self.opaque_fill = Some(color);
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.opaque_border = Some(border);
        self
    }
}

#[derive(Clone)]
struct SegmentLabelsRow {
    labels: Vec<String>,
    selected_index: Option<usize>,
    default_dark: bool,
    disabled: bool,
    height: f32,
}

impl Component for SegmentLabelsRow {
    fn build(&self, cx: &mut BuildCx) -> View {
        let active_fg = tone_foreground(cx, self.default_dark);
        let mut idle_fg = tone_muted_foreground(cx, self.default_dark);
        if self.disabled {
            idle_fg.a *= 0.45;
        }
        let mut row = Row::new().cross_axis_alignment(CrossAxisAlignment::Center);
        for (idx, label) in self.labels.iter().enumerate() {
            let mut fg = if self.selected_index == Some(idx) {
                active_fg
            } else {
                idle_fg
            };
            if self.disabled {
                fg.a *= 0.55;
            }
            row = row.push_child(
                Expanded::new().child(
                    SizedBox::height(self.height)
                        .expect("valid segment height")
                        .child(
                            Align::new(Alignment2D::CENTER).child(
                                TextLabel::new(label.clone())
                                    .ellipsis()
                                    .foreground(fg)
                                    .expect("valid segment label color"),
                            ),
                        ),
                ),
            );
        }
        Padding::new(crate::layout::Insets::symmetric(TRACK_PADDING_DP, 0.0))
            .expect("valid track padding")
            .child(row)
            .build(cx)
    }
}

impl Component for GlassSegmentedControl {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(LensBarInteractionState::default);
        cx.track(&state);
        let cur = *state.read();

        let count = self.choices.len();
        let selected_index = self
            .choices
            .iter()
            .position(|(value, _)| value == &self.selected);
        let active_index = selected_index.unwrap_or(0);

        let track_w = if cur.track_size.width > 1.0 {
            cur.track_size.width
        } else {
            (count.max(1) as f32) * 88.0 + 2.0 * TRACK_PADDING_DP
        };
        let track_h = self.height;
        let inner_w = (track_w - 2.0 * TRACK_PADDING_DP).max(1.0);
        let slot_w = if count > 0 {
            inner_w / count as f32
        } else {
            inner_w
        };
        let rest_h = (track_h - 2.0 * TRACK_PADDING_DP).max(16.0);
        let lifted_w = (slot_w + 10.0).min(track_w);
        let lifted_h = rest_h + 6.0;

        let target_cx = if let Some(local_x) = cur.drag_local_x {
            rubber_band_center_x(track_w, count, local_x)
        } else {
            slot_center_x(track_w, count, active_index)
        };
        let target_center = Point::new(target_cx, track_h * 0.5);
        let lifted = !self.disabled && (cur.pressed || self.preview_lifted);

        let dark = self.style.is_dark();
        let glass_enabled = self.glass_enabled && self.style.enabled;
        let lens_cfg = LensConfig {
            lifted_material: GlassMaterial::Lens,
            dark,
            rest_size: Size::new(slot_w.max(12.0), rest_h),
            lifted_size: Size::new(lifted_w.max(16.0), lifted_h),
            rest_radius: rest_h * 0.5,
            lifted_radius: lifted_h * 0.5,
            ..LensConfig::default()
        };

        let lens_out = Lens::use_motion(
            cx,
            lens_cfg,
            LensInput {
                lifted,
                target_center,
                pointer_kind: self.pointer_kind,
                acceleration: None,
            },
        );

        let track_radius = BorderRadius::all(track_h * 0.5).expect("valid track radius");
        let theme = cx.theme();
        let focus_ring = theme.button.focus_ring;

        let labels_view = SegmentLabelsRow {
            labels: self.choices.iter().map(|(_, l)| l.clone()).collect(),
            selected_index,
            default_dark: dark,
            disabled: self.disabled,
            height: track_h,
        }
        .into_child_view();

        let lens_left = (lens_out.center.x - lens_out.size.width * 0.5).max(0.0);
        let lens_top = (lens_out.center.y - lens_out.size.height * 0.5).max(0.0);

        let content_layer: View = if count == 0 {
            labels_view
        } else if glass_enabled {
            let lens_pill = BackdropFilter::from_spec(
                lens_out
                    .glass_spec(GlassMaterial::Lens, dark)
                    .tint(self.style.tint),
            )
            .border_radius(BorderRadius::all(lens_out.corner_radius).unwrap_or_default())
            .child(SizedBox::new(lens_out.size).expect("valid lens pill size"));
            let lens_tf =
                Transform::scale_xy(lens_out.transform.scale_x, lens_out.transform.scale_y)
                    .and_then(|tf| {
                        tf.with_translate(
                            lens_out.transform.translate_x,
                            lens_out.transform.translate_y,
                        )
                    })
                    .unwrap_or_else(|_| Transform::identity())
                    .child(lens_pill);
            let positioned_lens =
                LoosePosition::new(Point::new(lens_left, lens_top)).child(lens_tf);
            LensContentCapture::new()
                .child(
                    Stack::new()
                        .push_child(labels_view)
                        .push_child(positioned_lens),
                )
                .into_child_view()
        } else {
            let pill_fill = if self.disabled {
                theme.button.disabled.background
            } else {
                theme.button.selected.background
            };
            let pill_deco = BoxDecoration::new()
                .try_paint(Paint::Solid(pill_fill))
                .expect("valid opaque pill fill")
                .border(Border::all(theme.button.selected.border, 1.0).expect("valid pill border"))
                .border_radius(BorderRadius::all(lens_out.corner_radius).unwrap_or_default());
            let positioned_pill = LoosePosition::new(Point::new(lens_left, lens_top)).child(
                DecoratedBox::new(pill_deco)
                    .child(SizedBox::new(lens_out.size).expect("valid pill size")),
            );
            Stack::new()
                .push_child(positioned_pill)
                .push_child(labels_view)
                .into_child_view()
        };

        let track_box = SizedBox::height(track_h)
            .expect("valid track height")
            .child(content_layer);

        let track_surface: View = if glass_enabled {
            let glass = BackdropFilter::glass(self.style)
                .border_radius(track_radius)
                .child(track_box)
                .into_child_view();
            if cur.focused {
                DecoratedBox::new(
                    BoxDecoration::new()
                        .border(Border::all(focus_ring, 2.0).expect("valid focus ring"))
                        .border_radius(track_radius),
                )
                .child(glass)
                .into_child_view()
            } else {
                glass
            }
        } else {
            let fill = self
                .opaque_fill
                .or(self.style.fallback_fill)
                .unwrap_or_else(|| default_opaque_fill(dark));
            let border = if cur.focused {
                Border::all(focus_ring, 2.0).expect("valid focus ring")
            } else {
                self.opaque_border
                    .or(self.style.fallback_border)
                    .unwrap_or_else(|| default_opaque_border(dark))
            };
            DecoratedBox::new(
                BoxDecoration::new()
                    .try_paint(Paint::Solid(fill))
                    .expect("valid track fill")
                    .border(border)
                    .border_radius(track_radius),
            )
            .child(track_box)
            .into_child_view()
        };

        let st_layout = state.clone();
        let observed = LayoutObserver::new(move |rect| {
            let mut next = *st_layout.read();
            if next.track_size != rect.size() {
                next.track_size = rect.size();
                st_layout.set(next);
            }
        })
        .child(track_surface);

        View::new(
            SegmentedInteractionSurface {
                state,
                values: self.choices.iter().map(|(v, _)| v.clone()).collect(),
                selected_index: active_index,
                disabled: self.disabled,
                focus_handle: self.focus_handle,
                on_change: self.on_change.clone(),
            },
            vec![observed.into_child_view()],
            None,
        )
    }
}

struct SegmentedInteractionSurface {
    state: Signal<LensBarInteractionState>,
    values: Vec<String>,
    selected_index: usize,
    disabled: bool,
    focus_handle: Option<FocusHandle>,
    on_change: Option<Rc<dyn Fn(String)>>,
}

impl SegmentedInteractionSurface {
    fn emit(&self, index: usize) {
        if let Some(value) = self.values.get(index)
            && let Some(cb) = &self.on_change
        {
            cb(value.clone());
        }
    }
}

impl AnyView for SegmentedInteractionSurface {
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
            enabled: !self.disabled && !self.values.is_empty(),
            participates_in_tab_traversal: true,
            order: 0,
            handle: self.focus_handle.map(|h| h.0),
        })
    }

    fn pointer_cursor(&self) -> Option<CursorShape> {
        (!self.disabled && !self.values.is_empty()).then_some(CursorShape::Pointer)
    }

    fn handle_event(&self, event: &UiEvent, ctx: &mut EventCtx, rect: Rect) -> EventHandled {
        if self.disabled || self.values.is_empty() {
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
                        next.drag_local_x = Some(local_x);
                        next.track_size = rect.size();
                        ctx.capture_pointer(pointer.pointer_id);
                        ctx.request_focus_from_pointer();
                        self.state.set(next);
                        EventHandled::Handled
                    }
                    PointerPhase::Move if next.pressed => {
                        next.drag_local_x = Some(local_x);
                        self.state.set(next);
                        EventHandled::Handled
                    }
                    PointerPhase::Up if next.pressed => {
                        next.pressed = false;
                        next.drag_local_x = None;
                        ctx.release_pointer(pointer.pointer_id);
                        self.state.set(next);
                        let idx = slot_index_for_x(rect.size().width, self.values.len(), local_x);
                        self.emit(idx);
                        EventHandled::Handled
                    }
                    PointerPhase::Cancel if next.pressed => {
                        next.pressed = false;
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
            UiEvent::Keyboard(KeyboardEvent::KeyDown { key, .. }) => {
                let count = self.values.len();
                let next_idx = match key {
                    Key::ArrowLeft => Some((self.selected_index + count - 1) % count),
                    Key::ArrowRight => Some((self.selected_index + 1) % count),
                    Key::Home => Some(0),
                    Key::End => Some(count - 1),
                    Key::Enter | Key::NumpadEnter | Key::Space => Some(self.selected_index),
                    _ => None,
                };
                if let Some(idx) = next_idx {
                    self.emit(idx);
                    EventHandled::Handled
                } else {
                    EventHandled::Ignored
                }
            }
            _ => EventHandled::Ignored,
        }
    }
}
