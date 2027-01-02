//! Generic caller-controlled `Switch` toggle widget styled via `Theme` / `ControlStyle`,
//! plus the shared headless switch interaction core reused by `GlassSwitch`.

use crate::animation::{Curve, SpringSpec, TransitionSpec};
use crate::construction::IntoChildView;
use crate::decoration::{Border, BorderRadius, BoxDecoration, ClipBehavior};
use crate::effects::CursorShape;
use crate::input::event::{FocusEvent, Key, KeyboardEvent, PointerButton, PointerPhase, UiEvent};
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{BoxConstraints, LayoutConfigError, Point, Rect, Size};
use crate::paint::Paint;
use crate::signal::Signal;
use crate::text::TextMetrics;
use crate::theme::{AppearanceError, ControlStyle};
use crate::view::{AnyView, BuildCx, Component, FocusMetadata, View};
use crate::widgets::drag_recognizer::DEFAULT_DRAG_THRESHOLD_DP;
use crate::widgets::stack::LoosePosition;
use crate::widgets::{DecoratedBox, FocusHandle, InteractionState, SizedBox, Stack};
use std::rc::Rc;
use std::time::Duration;

const DEFAULT_WIDTH_DP: f32 = 48.0;
const DEFAULT_HEIGHT_DP: f32 = 26.0;
const MIN_WIDTH_DP: f32 = 32.0;
const MIN_HEIGHT_DP: f32 = 20.0;
const KNOB_TRACK_INSET_DP: f32 = 3.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SwitchState {
    pub pressed: bool,
    pub focused: bool,
    pub dragged: bool,
    pub press_origin_x: f32,
    pub drag_local_x: Option<f32>,
}

/// Resolves whether a focus ring should be visible from a [`FocusEvent`].
pub(crate) fn focus_visible_from_event(event: &FocusEvent) -> bool {
    match event {
        FocusEvent::GainedVisible => true,
        FocusEvent::VisibilityChanged(v) => *v,
        FocusEvent::Gained | FocusEvent::Lost => false,
    }
}

/// Computes the resting circular knob `(diameter, diameter)` for a switch of `width × height`.
pub(crate) fn switch_rest_knob_size(width: f32, height: f32) -> Size {
    let d = (height - 2.0 * KNOB_TRACK_INSET_DP)
        .max(14.0)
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

/// Caller-controlled toggle switch rendered with standard theme / `ControlStyle`
/// colors and zero backdrop-glass dependency.
#[derive(Clone)]
pub struct Switch {
    checked: bool,
    width: f32,
    height: f32,
    disabled: bool,
    style: Option<ControlStyle>,
    focus_handle: Option<FocusHandle>,
    on_change: Option<Rc<dyn Fn(bool)>>,
}

impl Switch {
    /// Creates a caller-controlled `Switch` displaying `checked`.
    pub fn new(checked: bool) -> Self {
        Self {
            checked,
            width: DEFAULT_WIDTH_DP,
            height: DEFAULT_HEIGHT_DP,
            disabled: false,
            style: None,
            focus_handle: None,
            on_change: None,
        }
    }

    /// Emits the requested boolean state when toggled by click, drag, or keyboard.
    pub fn on_change(mut self, callback: impl Fn(bool) + 'static) -> Self {
        self.on_change = Some(Rc::new(callback));
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn style(mut self, style: ControlStyle) -> Result<Self, AppearanceError> {
        style.validate()?;
        self.style = Some(style);
        Ok(self)
    }

    pub const fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus_handle = Some(handle);
        self
    }

    pub fn width(mut self, width: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("Switch.width", width)?;
        self.width = width.max(MIN_WIDTH_DP);
        Ok(self)
    }

    pub fn height(mut self, height: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("Switch.height", height)?;
        self.height = height.max(MIN_HEIGHT_DP);
        Ok(self)
    }
}

impl Component for Switch {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(SwitchState::default);
        cx.track(&state);
        let cur = *state.read();

        let width = self.width;
        let height = self.height;
        let knob_size = switch_rest_knob_size(width, height);
        let (off_cx, on_cx) = switch_knob_centers(width, height);
        let rest_cx = if self.checked { on_cx } else { off_cx };
        let target_cx = cur.drag_local_x.unwrap_or(rest_cx).clamp(off_cx, on_cx);

        let reduced_motion = cx.theme().reduced_motion;
        let spec = if cur.pressed || reduced_motion {
            TransitionSpec::tween(Duration::ZERO, Curve::Linear)
        } else {
            TransitionSpec::spring(SpringSpec::from_response_damping(0.24, 0.82))
        };
        let knob_cx = cx.use_animated_f32(target_cx, spec).value();

        let progress = if (on_cx - off_cx).abs() > 0.001 {
            ((knob_cx - off_cx) / (on_cx - off_cx)).clamp(0.0, 1.0)
        } else if self.checked {
            1.0
        } else {
            0.0
        };

        let style = self
            .style
            .clone()
            .unwrap_or_else(|| cx.theme().button.clone());
        let colors = style.resolve_state(&InteractionState {
            disabled: self.disabled,
            pressed: cur.pressed,
            selected: progress >= 0.5,
            focus_visible: cur.focused,
            ..Default::default()
        });
        let border = if cur.focused {
            Border::all(style.focus_ring, 2.0).expect("valid focus ring")
        } else {
            Border::all(colors.border, style.border_width.max(1.0)).expect("valid switch border")
        };

        let track_radius = BorderRadius::all(height * 0.5).expect("valid switch radius");
        let track = DecoratedBox::new(
            BoxDecoration::new()
                .try_paint(Paint::Solid(colors.background))
                .expect("valid switch track fill")
                .border(border)
                .border_radius(track_radius),
        )
        .clip_behavior(ClipBehavior::AntiAlias)
        .child(SizedBox::new(Size::new(width, height)).expect("valid switch size"));

        let knob_fill = colors.foreground;
        let knob_radius = BorderRadius::all(knob_size.height * 0.5).expect("valid knob radius");
        let knob_pos = Point::new(
            (knob_cx - knob_size.width * 0.5).clamp(0.0, (width - knob_size.width).max(0.0)),
            ((height - knob_size.height) * 0.5).max(0.0),
        );
        let knob = LoosePosition::new(knob_pos).child(
            DecoratedBox::new(
                BoxDecoration::new()
                    .try_paint(Paint::Solid(knob_fill))
                    .expect("valid switch knob fill")
                    .border_radius(knob_radius),
            )
            .child(SizedBox::new(knob_size).expect("valid switch knob size")),
        );

        let visual_tree = SizedBox::new(Size::new(width, height))
            .expect("valid switch size")
            .child(Stack::new().push_child(track).push_child(knob))
            .into_child_view();

        View::new(
            SwitchInteractive {
                state,
                checked: self.checked,
                disabled: self.disabled,
                focus_handle: self.focus_handle,
                on_change: self.on_change.clone(),
            },
            vec![visual_tree],
            None,
        )
    }
}

pub(crate) struct SwitchInteractive {
    pub state: Signal<SwitchState>,
    pub checked: bool,
    pub disabled: bool,
    pub focus_handle: Option<FocusHandle>,
    pub on_change: Option<Rc<dyn Fn(bool)>>,
}

impl SwitchInteractive {
    fn emit(&self, next_checked: bool) {
        if let Some(cb) = &self.on_change {
            cb(next_checked);
        }
    }
}

impl AnyView for SwitchInteractive {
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
                let focused = focus_visible_from_event(focus_event);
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
    fn switch_builders_validate_dimensions_and_style() {
        assert!(Switch::new(false).width(f32::NAN).is_err());
        assert!(Switch::new(false).height(-4.0).is_err());
        assert!(Switch::new(true).width(60.0).is_ok());
    }
}
