//! Generic horizontal `TabBar` & `TabItem` widgets styled via `Theme` /
//! `ControlStyle`, plus the shared single-select bar interaction & layout core reused
//! by `GlassTabBar` and `GlassSegmentedControl`.

use crate::LucideIcon;
use crate::animation::{Curve, SpringSpec, TransitionSpec, band};
use crate::construction::IntoChildView;
use crate::decoration::{Border, BorderRadius, BoxDecoration};
use crate::effects::CursorShape;
use crate::input::event::{Key, KeyboardEvent, PointerButton, PointerPhase, UiEvent};
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{
    Alignment2D, BoxConstraints, CrossAxisAlignment, Insets, LayoutConfigError, Point, Rect, Size,
};
use crate::paint::Paint;
use crate::scene::primitive::Color;
use crate::signal::Signal;
use crate::text::TextMetrics;
use crate::theme::{AppearanceError, ControlStyle};
use crate::view::{AnyView, BuildCx, Component, FocusMetadata, View};
use crate::widgets::stack::LoosePosition;
use crate::widgets::switch::focus_visible_from_event;
use crate::widgets::{
    Align, DecoratedBox, Expanded, FocusHandle, Icon, InteractionState, LayoutObserver, Padding,
    Row, SizedBox, Stack, TextLabel,
};
use std::rc::Rc;
use std::time::Duration;

const DEFAULT_HEIGHT_DP: f32 = 40.0;
const MIN_HEIGHT_DP: f32 = 28.0;
pub(crate) const BAR_TRACK_PADDING_DP: f32 = 4.0;
const RUBBER_BAND_RANGE_DP: f32 = 32.0;

/// Tab item descriptor shared by [`TabBar`] and [`GlassTabBar`](crate::widgets::GlassTabBar).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabItem {
    pub id: String,
    pub label: String,
    pub icon: Option<LucideIcon>,
    pub disabled: bool,
}

impl TabItem {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            disabled: false,
        }
    }

    pub const fn icon(mut self, icon: LucideIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BarInteractionState {
    pub pressed: bool,
    pub focused: bool,
    pub drag_local_x: Option<f32>,
    pub track_size: Size,
}

impl Default for BarInteractionState {
    fn default() -> Self {
        Self {
            pressed: false,
            focused: false,
            drag_local_x: None,
            track_size: Size::ZERO,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BarSlot {
    pub id: String,
    pub disabled: bool,
}

/// Computes the horizontal center of slot `index` inside a bar of `track_width`.
pub(crate) fn slot_center_x(track_width: f32, count: usize, index: usize) -> f32 {
    if count == 0 {
        return track_width * 0.5;
    }
    let inner_w = (track_width - 2.0 * BAR_TRACK_PADDING_DP).max(1.0);
    let slot_w = inner_w / count as f32;
    BAR_TRACK_PADDING_DP + slot_w * (index.min(count - 1) as f32 + 0.5)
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
    let inner_w = (track_width - 2.0 * BAR_TRACK_PADDING_DP).max(1.0);
    let slot_w = inner_w / count as f32;
    let rel = (local_x - BAR_TRACK_PADDING_DP).clamp(0.0, inner_w - 0.001);
    ((rel / slot_w).floor() as usize).min(count - 1)
}

/// Shared row builder rendering an evenly-spaced sequence of [`TabItem`]s with
/// optional icons and explicit active/idle foreground colors.
#[derive(Clone)]
pub(crate) struct BarSlotsRow {
    pub items: Vec<TabItem>,
    pub selected_index: Option<usize>,
    pub active_fg: Color,
    pub idle_fg: Color,
    pub bar_disabled: bool,
    pub height: f32,
}

impl Component for BarSlotsRow {
    fn build(&self, cx: &mut BuildCx) -> View {
        let mut row = Row::new().cross_axis_alignment(CrossAxisAlignment::Center);
        for (idx, item) in self.items.iter().enumerate() {
            let mut fg = if self.selected_index == Some(idx) {
                self.active_fg
            } else {
                self.idle_fg
            };
            if self.bar_disabled || item.disabled {
                fg.a *= 0.45;
            }
            let content: View = if let Some(icon) = item.icon {
                Row::new()
                    .gap(6.0)
                    .expect("valid tab icon gap")
                    .cross_axis_alignment(CrossAxisAlignment::Center)
                    .push_child(
                        Icon::new(icon)
                            .size(15.0)
                            .expect("valid tab icon size")
                            .foreground(fg)
                            .expect("valid tab icon color"),
                    )
                    .push_child(
                        TextLabel::new(item.label.clone())
                            .ellipsis()
                            .foreground(fg)
                            .expect("valid tab label color"),
                    )
                    .into_child_view()
            } else {
                TextLabel::new(item.label.clone())
                    .ellipsis()
                    .foreground(fg)
                    .expect("valid tab label color")
                    .into_child_view()
            };
            row = row.push_child(
                Expanded::new().child(
                    SizedBox::height(self.height)
                        .expect("valid tab height")
                        .child(Align::new(Alignment2D::CENTER).child(content)),
                ),
            );
        }
        Padding::new(Insets::symmetric(BAR_TRACK_PADDING_DP, 0.0))
            .expect("valid tab padding")
            .child(row)
            .build(cx)
    }
}

/// Caller-controlled horizontal tab bar styled via `Theme` / `ControlStyle` with
/// animated active capsule, keyboard navigation, and zero backdrop-glass dependency.
#[derive(Clone)]
pub struct TabBar {
    items: Vec<TabItem>,
    selected: String,
    height: f32,
    disabled: bool,
    style: Option<ControlStyle>,
    focus_handle: Option<FocusHandle>,
    on_select: Option<Rc<dyn Fn(String)>>,
}

impl TabBar {
    pub fn new(items: impl IntoIterator<Item = TabItem>, selected: impl Into<String>) -> Self {
        Self {
            items: items.into_iter().collect(),
            selected: selected.into(),
            height: DEFAULT_HEIGHT_DP,
            disabled: false,
            style: None,
            focus_handle: None,
            on_select: None,
        }
    }

    pub fn on_select(mut self, callback: impl Fn(String) + 'static) -> Self {
        self.on_select = Some(Rc::new(callback));
        self
    }

    pub fn height(mut self, height: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("TabBar.height", height)?;
        self.height = height.max(MIN_HEIGHT_DP);
        Ok(self)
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
}

impl Component for TabBar {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(BarInteractionState::default);
        cx.track(&state);
        let cur = *state.read();

        let count = self.items.len();
        let selected_index = self.items.iter().position(|it| it.id == self.selected);
        let active_index = selected_index.unwrap_or(0);

        let track_w = if cur.track_size.width > 1.0 {
            cur.track_size.width
        } else {
            (count.max(1) as f32) * 104.0 + 2.0 * BAR_TRACK_PADDING_DP
        };
        let track_h = self.height;
        let inner_w = (track_w - 2.0 * BAR_TRACK_PADDING_DP).max(1.0);
        let slot_w = if count > 0 {
            inner_w / count as f32
        } else {
            inner_w
        };
        let pill_h = (track_h - 2.0 * BAR_TRACK_PADDING_DP).max(18.0);
        let pill_w = slot_w.max(16.0);

        let target_cx = if let Some(local_x) = cur.drag_local_x {
            rubber_band_center_x(track_w, count, local_x)
        } else {
            slot_center_x(track_w, count, active_index)
        };
        let reduced_motion = cx.theme().reduced_motion;
        let pill_spec = if cur.pressed || reduced_motion {
            TransitionSpec::tween(Duration::ZERO, Curve::Linear)
        } else {
            TransitionSpec::spring(SpringSpec::from_response_damping(0.24, 0.82))
        };
        let pill_cx = cx.use_animated_f32(target_cx, pill_spec).value();

        let style = self
            .style
            .clone()
            .unwrap_or_else(|| cx.theme().button.clone());
        let track_colors = style.resolve_state(&InteractionState {
            disabled: self.disabled,
            focus_visible: cur.focused,
            ..Default::default()
        });
        let pill_colors = style.resolve_state(&InteractionState {
            disabled: self.disabled,
            pressed: cur.pressed,
            selected: true,
            focus_visible: cur.focused,
            ..Default::default()
        });

        let tabs_row = BarSlotsRow {
            items: self.items.clone(),
            selected_index,
            active_fg: pill_colors.foreground,
            idle_fg: track_colors.foreground,
            bar_disabled: self.disabled,
            height: track_h,
        }
        .into_child_view();

        let content: View = if count == 0 {
            tabs_row
        } else {
            let pill_left = (pill_cx - pill_w * 0.5).max(0.0);
            let pill_top = ((track_h - pill_h) * 0.5).max(0.0);
            let pill = LoosePosition::new(Point::new(pill_left, pill_top)).child(
                DecoratedBox::new(
                    BoxDecoration::new()
                        .try_paint(Paint::Solid(pill_colors.background))
                        .expect("valid tab pill fill")
                        .border(Border::all(pill_colors.border, 1.0).expect("valid tab border"))
                        .border_radius(BorderRadius::all(pill_h * 0.5).expect("valid pill radius")),
                )
                .child(SizedBox::new(Size::new(pill_w, pill_h)).expect("valid tab pill size")),
            );
            Stack::new()
                .push_child(pill)
                .push_child(tabs_row)
                .into_child_view()
        };

        let track_radius = BorderRadius::all(track_h * 0.5).expect("valid tab bar radius");
        let track_border = if cur.focused {
            Border::all(style.focus_ring, 2.0).expect("valid focus ring")
        } else {
            Border::all(track_colors.border, style.border_width.max(1.0))
                .expect("valid track border")
        };

        let surface = DecoratedBox::new(
            BoxDecoration::new()
                .try_paint(Paint::Solid(track_colors.background))
                .expect("valid tab bar fill")
                .border(track_border)
                .border_radius(track_radius),
        )
        .child(
            SizedBox::height(track_h)
                .expect("valid tab height")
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
        .child(surface);

        View::new(
            BarInteractive {
                state,
                slots: self
                    .items
                    .iter()
                    .map(|it| BarSlot {
                        id: it.id.clone(),
                        disabled: it.disabled,
                    })
                    .collect(),
                selected_index: active_index,
                disabled: self.disabled,
                focus_handle: self.focus_handle,
                on_select: self.on_select.clone(),
            },
            vec![observed.into_child_view()],
            None,
        )
    }
}

/// Shared single-select bar `AnyView` handler for [`TabBar`],
/// [`GlassTabBar`](crate::widgets::GlassTabBar), and
/// [`GlassSegmentedControl`](crate::widgets::GlassSegmentedControl).
pub(crate) struct BarInteractive {
    pub state: Signal<BarInteractionState>,
    pub slots: Vec<BarSlot>,
    pub selected_index: usize,
    pub disabled: bool,
    pub focus_handle: Option<FocusHandle>,
    pub on_select: Option<Rc<dyn Fn(String)>>,
}

impl BarInteractive {
    fn enabled_indices(&self) -> Vec<usize> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| (!s.disabled).then_some(i))
            .collect()
    }

    fn emit(&self, index: usize) {
        if let Some(slot) = self.slots.get(index)
            && !slot.disabled
            && let Some(cb) = &self.on_select
        {
            cb(slot.id.clone());
        }
    }
}

impl AnyView for BarInteractive {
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
            enabled: !self.disabled && !self.enabled_indices().is_empty(),
            participates_in_tab_traversal: true,
            order: 0,
            handle: self.focus_handle.map(|h| h.0),
        })
    }

    fn pointer_cursor(&self) -> Option<CursorShape> {
        (!self.disabled && !self.enabled_indices().is_empty()).then_some(CursorShape::Pointer)
    }

    fn hit_test(&self, point: Point, rect: Rect) -> bool {
        rect.contains(point)
    }

    fn handle_event(&self, event: &UiEvent, ctx: &mut EventCtx, rect: Rect) -> EventHandled {
        if self.disabled || self.slots.is_empty() {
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
                        let idx = slot_index_for_x(rect.size().width, self.slots.len(), local_x);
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
                let focused = focus_visible_from_event(focus_event);
                if next.focused != focused {
                    next.focused = focused;
                    self.state.set(next);
                }
                EventHandled::Ignored
            }
            UiEvent::Keyboard(KeyboardEvent::KeyDown { key, .. }) => {
                let enabled = self.enabled_indices();
                if enabled.is_empty() {
                    return EventHandled::Ignored;
                }
                let next_idx = match key {
                    Key::ArrowLeft => Some(
                        enabled
                            .iter()
                            .rev()
                            .copied()
                            .find(|&i| i < self.selected_index)
                            .unwrap_or(*enabled.last().unwrap()),
                    ),
                    Key::ArrowRight => Some(
                        enabled
                            .iter()
                            .copied()
                            .find(|&i| i > self.selected_index)
                            .unwrap_or(enabled[0]),
                    ),
                    Key::Home => Some(enabled[0]),
                    Key::End => Some(*enabled.last().unwrap()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_slot_math_maps_centers_and_indices() {
        let w = 308.0; // inner = 300 -> 100dp per slot
        assert!((slot_center_x(w, 3, 0) - 54.0).abs() < 1e-4);
        assert!((slot_center_x(w, 3, 1) - 154.0).abs() < 1e-4);
        assert!((slot_center_x(w, 3, 2) - 254.0).abs() < 1e-4);
        assert_eq!(slot_index_for_x(w, 3, 10.0), 0);
        assert_eq!(slot_index_for_x(w, 3, 154.0), 1);
        assert_eq!(slot_index_for_x(w, 3, 400.0), 2);
    }

    #[test]
    fn tab_bar_builder_validates_height() {
        assert!(TabBar::new([], "a").height(f32::NAN).is_err());
        assert!(TabBar::new([], "a").height(-5.0).is_err());
        assert!(TabBar::new([], "a").height(40.0).is_ok());
    }
}
