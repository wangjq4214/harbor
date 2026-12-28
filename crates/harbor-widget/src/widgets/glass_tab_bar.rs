//! Reusable `GlassTabBar` with drag-lifted `Lens`, `uContent` label/icon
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
use crate::construction::IntoChildView;
use crate::decoration::{Border, BorderRadius, BoxDecoration};
use crate::effects::CursorShape;
use crate::glass::{GlassMaterial, Lens, LensConfig, LensInput, PointerKind};
use crate::icon::LucideIcon;
use crate::input::event::{FocusEvent, Key, KeyboardEvent, PointerButton, PointerPhase, UiEvent};
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{Alignment2D, BoxConstraints, CrossAxisAlignment, Insets, Point, Rect, Size};
use crate::paint::Paint;
use crate::scene::primitive::Color;
use crate::signal::Signal;
use crate::text::TextMetrics;
use crate::theme::ColorConfigError;
use crate::view::{AnyView, BuildCx, Component, FocusMetadata, View};
use crate::widgets::glass_segmented::{
    LensBarInteractionState, rubber_band_center_x, slot_center_x, slot_index_for_x,
};
use crate::widgets::glass_surface::{
    LoosePosition, default_opaque_border, default_opaque_fill, tone_foreground,
    tone_muted_foreground,
};
use crate::widgets::{
    Align, BackdropFilter, DecoratedBox, Expanded, FocusHandle, Icon, LayoutObserver,
    LensContentCapture, Padding, Row, SizedBox, Stack, TextLabel, Transform,
};
use std::rc::Rc;

const TAB_TRACK_PADDING_DP: f32 = 4.0;

/// Tab item descriptor for [`GlassTabBar`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlassTabItem {
    pub id: String,
    pub label: String,
    pub icon: Option<LucideIcon>,
    pub disabled: bool,
}

impl GlassTabItem {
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

/// Horizontal Liquid Glass tab bar with drag-lifted `Lens` active capsule,
/// `uContent` label/icon refraction + RGB fringe, end-of-bar rubber-banding,
/// keyboard navigation (`ArrowLeft`/`ArrowRight`/`Home`/`End`), and opaque fallback.
#[derive(Clone)]
pub struct GlassTabBar {
    items: Vec<GlassTabItem>,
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
    on_select: Option<Rc<dyn Fn(String)>>,
}

impl GlassTabBar {
    pub fn new(items: impl IntoIterator<Item = GlassTabItem>, selected: impl Into<String>) -> Self {
        let mut unique = Vec::new();
        for item in items {
            if !unique
                .iter()
                .any(|existing: &GlassTabItem| existing.id == item.id)
            {
                unique.push(item);
            }
        }
        Self {
            items: unique,
            selected: selected.into(),
            style: GlassStyle::regular().dark(true),
            glass_enabled: true,
            height: 46.0,
            disabled: false,
            preview_lifted: false,
            focus_handle: None,
            pointer_kind: PointerKind::Mouse,
            opaque_fill: None,
            opaque_border: None,
            on_select: None,
        }
    }

    /// Emits the selected tab ID when the user clicks, drags and releases, or navigates by keyboard.
    pub fn on_select(mut self, callback: impl Fn(String) + 'static) -> Self {
        self.on_select = Some(Rc::new(callback));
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
        crate::layout::configuration::validate_scalar("GlassTabBar.height", height)?;
        self.height = height.max(28.0);
        Ok(self)
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Forces the active tab capsule into its lifted `Lens` state (useful for previews and GPU tests).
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
        crate::theme::validate_color("GlassTabBar.opaque_fill", color)?;
        self.opaque_fill = Some(color);
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.opaque_border = Some(border);
        self
    }
}

#[derive(Clone)]
struct TabItemsRow {
    items: Vec<GlassTabItem>,
    selected_index: Option<usize>,
    default_dark: bool,
    bar_disabled: bool,
    height: f32,
}

impl Component for TabItemsRow {
    fn build(&self, cx: &mut BuildCx) -> View {
        let active_fg = tone_foreground(cx, self.default_dark);
        let idle_fg = tone_muted_foreground(cx, self.default_dark);
        let mut row = Row::new().cross_axis_alignment(CrossAxisAlignment::Center);
        for (idx, item) in self.items.iter().enumerate() {
            let mut fg = if self.selected_index == Some(idx) {
                active_fg
            } else {
                idle_fg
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
        Padding::new(Insets::symmetric(TAB_TRACK_PADDING_DP, 0.0))
            .expect("valid tab padding")
            .child(row)
            .build(cx)
    }
}

impl Component for GlassTabBar {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(LensBarInteractionState::default);
        cx.track(&state);
        let cur = *state.read();

        let count = self.items.len();
        let selected_index = self.items.iter().position(|it| it.id == self.selected);
        let active_index = selected_index.unwrap_or(0);

        let track_w = if cur.track_size.width > 1.0 {
            cur.track_size.width
        } else {
            (count.max(1) as f32) * 104.0 + 2.0 * TAB_TRACK_PADDING_DP
        };
        let track_h = self.height;
        let inner_w = (track_w - 2.0 * TAB_TRACK_PADDING_DP).max(1.0);
        let slot_w = if count > 0 {
            inner_w / count as f32
        } else {
            inner_w
        };
        let rest_h = (track_h - 2.0 * TAB_TRACK_PADDING_DP).max(18.0);
        let lifted_w = (slot_w + 12.0).min(track_w);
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
            rest_size: Size::new(slot_w.max(16.0), rest_h),
            lifted_size: Size::new(lifted_w.max(20.0), lifted_h),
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

        let track_radius = BorderRadius::all(track_h * 0.5).expect("valid tab bar radius");
        let theme = cx.theme();
        let focus_ring = theme.button.focus_ring;

        let tabs_row = TabItemsRow {
            items: self.items.clone(),
            selected_index,
            default_dark: dark,
            bar_disabled: self.disabled,
            height: track_h,
        }
        .into_child_view();

        let lens_left = (lens_out.center.x - lens_out.size.width * 0.5).max(0.0);
        let lens_top = (lens_out.center.y - lens_out.size.height * 0.5).max(0.0);

        let content_layer: View = if count == 0 {
            tabs_row
        } else if glass_enabled {
            let lens_pill = BackdropFilter::from_spec(
                lens_out
                    .glass_spec(GlassMaterial::Lens, dark)
                    .tint(self.style.tint),
            )
            .border_radius(BorderRadius::all(lens_out.corner_radius).unwrap_or_default())
            .child(SizedBox::new(lens_out.size).expect("valid tab lens size"));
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
                        .push_child(tabs_row)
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
                .expect("valid tab pill fill")
                .border(Border::all(theme.button.selected.border, 1.0).expect("valid tab border"))
                .border_radius(BorderRadius::all(lens_out.corner_radius).unwrap_or_default());
            let positioned_pill = LoosePosition::new(Point::new(lens_left, lens_top)).child(
                DecoratedBox::new(pill_deco)
                    .child(SizedBox::new(lens_out.size).expect("valid tab pill size")),
            );
            Stack::new()
                .push_child(positioned_pill)
                .push_child(tabs_row)
                .into_child_view()
        };

        let track_box = SizedBox::height(track_h)
            .expect("valid tab track height")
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
                    .expect("valid tab bar fill")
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
            TabBarInteractionSurface {
                state,
                items: self.items.clone(),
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

struct TabBarInteractionSurface {
    state: Signal<LensBarInteractionState>,
    items: Vec<GlassTabItem>,
    selected_index: usize,
    disabled: bool,
    focus_handle: Option<FocusHandle>,
    on_select: Option<Rc<dyn Fn(String)>>,
}

impl TabBarInteractionSurface {
    fn enabled_indices(&self) -> Vec<usize> {
        self.items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| (!it.disabled).then_some(i))
            .collect()
    }

    fn emit(&self, index: usize) {
        if let Some(item) = self.items.get(index)
            && !item.disabled
            && let Some(cb) = &self.on_select
        {
            cb(item.id.clone());
        }
    }
}

impl AnyView for TabBarInteractionSurface {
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

    fn handle_event(&self, event: &UiEvent, ctx: &mut EventCtx, rect: Rect) -> EventHandled {
        if self.disabled || self.items.is_empty() {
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
                        let idx = slot_index_for_x(rect.size().width, self.items.len(), local_x);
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
