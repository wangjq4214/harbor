//! Generic caller-controlled 2D `Pad` widget (`x, y` in `[0.0..=1.0]`) styled via
//! `Theme` / `ControlStyle`, plus shared headless pad interaction core reused by `GlassPad`.

use crate::animation::{Curve, SpringSpec, TransitionSpec};
use crate::construction::IntoChildView;
use crate::decoration::{Border, BorderRadius, BoxDecoration, ClipBehavior, DecorationError};
use crate::effects::CursorShape;
use crate::input::event::{Key, KeyboardEvent, PointerButton, PointerPhase, UiEvent};
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{BoxConstraints, LayoutConfigError, Point, Rect, Size};
use crate::paint::Paint;
use crate::signal::Signal;
use crate::text::TextMetrics;
use crate::theme::{AppearanceError, ControlStyle};
use crate::view::{AnyView, BuildCx, Component, FocusMetadata, View};
use crate::widgets::stack::LoosePosition;
use crate::widgets::switch::focus_visible_from_event;
use crate::widgets::{DecoratedBox, FocusHandle, InteractionState, SizedBox, Stack};
use std::rc::Rc;
use std::time::Duration;

const DEFAULT_PAD_WIDTH_DP: f32 = 220.0;
const DEFAULT_PAD_HEIGHT_DP: f32 = 160.0;
const MIN_PAD_DIM_DP: f32 = 48.0;
const DEFAULT_CORNER_RADIUS_DP: f32 = 16.0;
const HANDLE_REST_DIAMETER_DP: f32 = 24.0;
const HANDLE_EDGE_INSET_DP: f32 = 14.0;
const DEFAULT_STEP: f32 = 0.05;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PadState {
    pub pressed: bool,
    pub focused: bool,
    pub last_emitted: Option<(f32, f32)>,
}

#[inline]
pub(crate) fn sanitize_unit(v: f32) -> f32 {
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

/// Caller-controlled 2D XY `Pad` (`x, y` in `[0.0..=1.0]`) styled via `Theme` /
/// `ControlStyle` with zero backdrop-glass dependency.
#[derive(Clone)]
pub struct Pad {
    x: f32,
    y: f32,
    size: Size,
    corner_radius: f32,
    fill: Option<Paint>,
    step: f32,
    style: Option<ControlStyle>,
    disabled: bool,
    focus_handle: Option<FocusHandle>,
    on_change: Option<Rc<dyn Fn(f32, f32)>>,
    on_commit: Option<Rc<dyn Fn(f32, f32)>>,
}

impl Pad {
    /// Creates a caller-controlled `Pad` at `(x, y)` clamped to `[0.0, 1.0]`.
    pub fn new(x: f32, y: f32) -> Self {
        Self {
            x: sanitize_unit(x),
            y: sanitize_unit(y),
            size: Size::new(DEFAULT_PAD_WIDTH_DP, DEFAULT_PAD_HEIGHT_DP),
            corner_radius: DEFAULT_CORNER_RADIUS_DP,
            fill: None,
            step: DEFAULT_STEP,
            style: None,
            disabled: false,
            focus_handle: None,
            on_change: None,
            on_commit: None,
        }
    }

    pub fn on_change(mut self, callback: impl Fn(f32, f32) + 'static) -> Self {
        self.on_change = Some(Rc::new(callback));
        self
    }

    pub fn on_commit(mut self, callback: impl Fn(f32, f32) + 'static) -> Self {
        self.on_commit = Some(Rc::new(callback));
        self
    }

    pub fn size(mut self, size: Size) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("Pad.width", size.width)?;
        crate::layout::configuration::validate_scalar("Pad.height", size.height)?;
        self.size = Size::new(
            size.width.max(MIN_PAD_DIM_DP),
            size.height.max(MIN_PAD_DIM_DP),
        );
        Ok(self)
    }

    pub fn width(mut self, width: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("Pad.width", width)?;
        self.size.width = width.max(MIN_PAD_DIM_DP);
        Ok(self)
    }

    pub fn height(mut self, height: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("Pad.height", height)?;
        self.size.height = height.max(MIN_PAD_DIM_DP);
        Ok(self)
    }

    pub fn corner_radius(mut self, radius: f32) -> Result<Self, DecorationError> {
        if !radius.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "Pad.corner_radius",
            });
        }
        if radius < 0.0 {
            return Err(DecorationError::Negative {
                field: "Pad.corner_radius",
            });
        }
        self.corner_radius = radius;
        Ok(self)
    }

    pub fn fill(mut self, paint: Paint) -> Result<Self, DecorationError> {
        let _ = BoxDecoration::new().try_paint(paint)?;
        self.fill = Some(paint);
        Ok(self)
    }

    pub fn step(mut self, step: f32) -> Result<Self, LayoutConfigError> {
        crate::widgets::slider::validate_slider_step("Pad.step", step)?;
        self.step = step;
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

impl Component for Pad {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(PadState::default);
        cx.track(&state);
        let cur = *state.read();

        let size = self.size;
        let radius = BorderRadius::all(self.corner_radius).expect("validated corner radius");
        let target_center = pad_values_to_center(self.x, self.y, size);

        let reduced_motion = cx.theme().reduced_motion;
        let spec = if cur.pressed || reduced_motion {
            TransitionSpec::tween(Duration::ZERO, Curve::Linear)
        } else {
            TransitionSpec::spring(SpringSpec::from_response_damping(0.22, 0.80))
        };
        let cx_anim = cx.use_animated_f32(target_center.x, spec).value();
        let cy_anim = cx.use_animated_f32(target_center.y, spec).value();

        let style = self
            .style
            .clone()
            .unwrap_or_else(|| cx.theme().button.clone());
        let surface_colors = style.resolve_state(&InteractionState {
            disabled: self.disabled,
            focus_visible: cur.focused,
            ..Default::default()
        });
        let handle_colors = style.resolve_state(&InteractionState {
            disabled: self.disabled,
            pressed: cur.pressed,
            selected: true,
            focus_visible: cur.focused,
            ..Default::default()
        });

        let border = if cur.focused {
            Border::all(style.focus_ring, 2.0).expect("valid focus ring")
        } else {
            Border::all(surface_colors.border, style.border_width.max(1.0))
                .expect("valid pad border")
        };

        let pad_paint = self.fill.unwrap_or(Paint::Solid(surface_colors.background));
        let pad_box = DecoratedBox::new(
            BoxDecoration::new()
                .try_paint(pad_paint)
                .expect("validated pad fill")
                .border(border)
                .border_radius(radius),
        )
        .clip_behavior(ClipBehavior::AntiAlias)
        .child(SizedBox::new(size).expect("valid pad size"));

        let handle_size = Size::new(HANDLE_REST_DIAMETER_DP, HANDLE_REST_DIAMETER_DP);
        let handle_left = (cx_anim - handle_size.width * 0.5)
            .clamp(0.0, (size.width - handle_size.width).max(0.0));
        let handle_top = (cy_anim - handle_size.height * 0.5)
            .clamp(0.0, (size.height - handle_size.height).max(0.0));
        let handle_radius =
            BorderRadius::all(handle_size.height * 0.5).expect("valid handle radius");
        let handle = LoosePosition::new(Point::new(handle_left, handle_top)).child(
            DecoratedBox::new(
                BoxDecoration::new()
                    .try_paint(Paint::Solid(handle_colors.foreground))
                    .expect("valid handle fill")
                    .border(Border::all(handle_colors.border, 1.5).expect("valid handle border"))
                    .border_radius(handle_radius),
            )
            .child(SizedBox::new(handle_size).expect("valid handle size")),
        );

        let content = SizedBox::new(size)
            .expect("valid pad size")
            .child(Stack::new().push_child(pad_box).push_child(handle))
            .into_child_view();

        View::new(
            PadInteractive {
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

pub(crate) struct PadInteractive {
    pub state: Signal<PadState>,
    pub x: f32,
    pub y: f32,
    pub step: f32,
    pub disabled: bool,
    pub focus_handle: Option<FocusHandle>,
    pub on_change: Option<Rc<dyn Fn(f32, f32)>>,
    pub on_commit: Option<Rc<dyn Fn(f32, f32)>>,
}

impl PadInteractive {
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

impl AnyView for PadInteractive {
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
                let focused = focus_visible_from_event(focus_event);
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
        assert!(Pad::new(0.5, 0.5).width(f32::NAN).is_err());
        assert!(Pad::new(0.5, 0.5).height(-10.0).is_err());
        assert!(Pad::new(0.5, 0.5).corner_radius(-1.0).is_err());
        assert!(Pad::new(0.5, 0.5).step(0.0).is_err());
    }
}
