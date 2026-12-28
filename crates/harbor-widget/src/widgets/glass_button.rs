//! Reusable `GlassButton` with capsule/rounded variants, tactile press/drag `Flex`
//! + `Glow`, keyboard focus/activation, `Auto Tone` contrast, and opaque fallback.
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
use crate::construction::{
    ChildConstructionError, Children, IntoChildView, SingleChild, WithChildren,
};
use crate::decoration::{Border, BorderRadius, BoxDecoration, DecorationError};
use crate::effects::CursorShape;
use crate::glass::{GlassFlex, GlassFlexConfig, GlassFlexInput, GlassGlow, PointerKind};
use crate::icon::LucideIcon;
use crate::input::event::{
    FocusEvent, Key, KeyboardEvent, PointerBoundaryKind, PointerButton, PointerPhase, UiEvent,
};
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{BoxConstraints, CrossAxisAlignment, Insets, Point, Rect, Size};
use crate::paint::Paint;
use crate::scene::primitive::Color;
use crate::signal::Signal;
use crate::text::TextMetrics;
use crate::theme::ColorConfigError;
use crate::view::{AnyView, BuildCx, Component, FocusMetadata, View};
use crate::widgets::glass_surface::{default_opaque_border, default_opaque_fill, tone_foreground};
use crate::widgets::{
    BackdropFilter, DecoratedBox, FocusHandle, Icon, LayoutObserver, Padding, Row, TextLabel,
    Transform,
};
use std::rc::Rc;

type ClickHandler = Rc<dyn Fn(&mut EventCtx)>;

/// Shape variant for [`GlassButton`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum GlassButtonShape {
    /// Full pill/capsule corners (`999.0 dp`, clamped to half shortest side at paint time).
    #[default]
    Capsule,
    /// Explicit rounded Squircle corner radius in logical dp.
    Rounded(f32),
}

impl GlassButtonShape {
    fn to_border_radius(self) -> BorderRadius {
        let r = match self {
            Self::Capsule => 999.0,
            Self::Rounded(radius) => radius.max(0.0),
        };
        BorderRadius::all(r).unwrap_or_default()
    }
}

#[derive(Clone)]
enum BuiltinContent {
    Text(String),
    IconText(LucideIcon, String),
    IconOnly(LucideIcon),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct GlassButtonState {
    hovered: bool,
    pressed: bool,
    focused: bool,
    press_origin: Point,
    pointer_pos: Point,
    drag_delta: Point,
    bounds: Option<Rect>,
}

impl Default for GlassButtonState {
    fn default() -> Self {
        Self {
            hovered: false,
            pressed: false,
            focused: false,
            press_origin: Point::ZERO,
            pointer_pos: Point::ZERO,
            drag_delta: Point::ZERO,
            bounds: None,
        }
    }
}

/// Interactive Liquid Glass button with capsule or rounded Squircle geometry,
/// press/drag `Flex` + `Glow`, keyboard activation, `Auto Tone` contrast,
/// and opaque/HighContrast degradation.
#[derive(Clone)]
pub struct GlassButton {
    style: GlassStyle,
    glass_enabled: bool,
    shape: GlassButtonShape,
    padding: Insets,
    disabled: bool,
    selected: bool,
    focus_handle: Option<FocusHandle>,
    flex_config: GlassFlexConfig,
    pointer_kind: PointerKind,
    opaque_fill: Option<Color>,
    opaque_border: Option<Border>,
    builtin: Option<BuiltinContent>,
    child: Option<View>,
    on_click: Option<ClickHandler>,
}

impl Default for GlassButton {
    fn default() -> Self {
        Self::new()
    }
}

impl GlassButton {
    /// Creates an empty single-slot `GlassButton`.
    pub fn new() -> Self {
        Self {
            style: GlassStyle::regular().dark(true),
            glass_enabled: true,
            shape: GlassButtonShape::Capsule,
            padding: Insets::symmetric(14.0, 8.0),
            disabled: false,
            selected: false,
            focus_handle: None,
            flex_config: GlassFlexConfig::default(),
            pointer_kind: PointerKind::Mouse,
            opaque_fill: None,
            opaque_border: None,
            builtin: None,
            child: None,
            on_click: None,
        }
    }

    /// Creates a `GlassButton` with a text label.
    pub fn text(label: impl Into<String>) -> Self {
        Self {
            builtin: Some(BuiltinContent::Text(label.into())),
            ..Self::new()
        }
    }

    /// Creates a `GlassButton` with a leading icon and text label.
    pub fn icon(icon: LucideIcon, label: impl Into<String>) -> Self {
        Self {
            builtin: Some(BuiltinContent::IconText(icon, label.into())),
            ..Self::new()
        }
    }

    /// Creates a compact icon-only `GlassButton`.
    pub fn icon_only(icon: LucideIcon) -> Self {
        Self {
            padding: Insets::all(8.0),
            builtin: Some(BuiltinContent::IconOnly(icon)),
            ..Self::new()
        }
    }

    /// Replaces the single child slot (clearing any built-in text/icon content).
    pub fn child(mut self, child: impl IntoChildView) -> Self {
        self.builtin = None;
        self.child = Some(child.into_child_view());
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

    /// Selects [`GlassButtonShape::Capsule`] or [`GlassButtonShape::Rounded`].
    pub fn shape(mut self, shape: GlassButtonShape) -> Result<Self, DecorationError> {
        if let GlassButtonShape::Rounded(r) = shape {
            if !r.is_finite() {
                return Err(DecorationError::NonFinite {
                    field: "glass_button.radius",
                });
            }
            if r < 0.0 {
                return Err(DecorationError::Negative {
                    field: "glass_button.radius",
                });
            }
        }
        self.shape = shape;
        Ok(self)
    }

    /// Sets interior padding (`f32` or `Insets`).
    pub fn padding(mut self, padding: impl Into<Insets>) -> Result<Self, crate::LayoutConfigError> {
        let insets = padding.into();
        insets.validate()?;
        self.padding = insets;
        Ok(self)
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub const fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub const fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus_handle = Some(handle);
        self
    }

    pub(crate) const fn flex_config(mut self, config: GlassFlexConfig) -> Self {
        self.flex_config = config;
        self
    }

    pub(crate) const fn pointer_kind(mut self, kind: PointerKind) -> Self {
        self.pointer_kind = kind;
        self
    }

    pub fn opaque_fill(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassButton.opaque_fill", color)?;
        self.opaque_fill = Some(color);
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.opaque_border = Some(border);
        self
    }

    /// Runs on activation via primary click or keyboard `Enter`/`Space`.
    pub fn on_click(mut self, handler: impl Fn(&mut EventCtx) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl WithChildren for GlassButton {
    type Capability = SingleChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        self.builtin = None;
        children.into_single("GlassButton", &mut self.child)?;
        Ok(self)
    }
}

/// Descendant content component rendered *inside* `BackdropFilter::glass` so
/// `cx.glass_tone()` reflects live `Auto Tone` adaptation.
#[derive(Clone)]
struct GlassButtonBuiltinView {
    content: BuiltinContent,
    default_dark: bool,
    disabled: bool,
    icon_size: f32,
    gap: f32,
}

impl Component for GlassButtonBuiltinView {
    fn build(&self, cx: &mut BuildCx) -> View {
        let mut fg = tone_foreground(cx, self.default_dark);
        if self.disabled {
            fg.a *= 0.45;
        }
        match &self.content {
            BuiltinContent::Text(text) => TextLabel::new(text.clone())
                .ellipsis()
                .foreground(fg)
                .expect("valid button foreground")
                .build(cx),
            BuiltinContent::IconOnly(icon) => Icon::new(*icon)
                .size(self.icon_size)
                .expect("valid icon size")
                .foreground(fg)
                .expect("valid icon foreground")
                .build(cx),
            BuiltinContent::IconText(icon, text) => Row::new()
                .gap(self.gap)
                .expect("valid gap")
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .push_child(
                    Icon::new(*icon)
                        .size(self.icon_size)
                        .expect("valid icon size")
                        .foreground(fg)
                        .expect("valid icon foreground"),
                )
                .push_child(
                    TextLabel::new(text.clone())
                        .ellipsis()
                        .foreground(fg)
                        .expect("valid button foreground"),
                )
                .build(cx),
        }
    }
}

impl Component for GlassButton {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(GlassButtonState::default);
        cx.track(&state);
        let cur = *state.read();

        let origin = cur
            .bounds
            .map(|r| Point::new((r.min.x + r.max.x) * 0.5, (r.min.y + r.max.y) * 0.5))
            .unwrap_or(cur.pointer_pos);

        let flex_out = GlassFlex::use_motion(
            cx,
            self.flex_config,
            GlassFlexInput {
                pressed: !self.disabled && cur.pressed,
                hovered: !self.disabled && cur.hovered,
                pointer_position: cur.pointer_pos,
                drag_delta: if self.disabled {
                    Point::ZERO
                } else {
                    cur.drag_delta
                },
                origin,
                pointer_kind: self.pointer_kind,
                release_impulse: None,
            },
        );

        let radius = self.shape.to_border_radius();
        let theme = cx.theme();
        let focus_ring = theme.button.focus_ring;
        let icon_size = theme.button.icon_size;
        let gap = theme.spacing;

        let inner_content: View = if let Some(builtin) = &self.builtin {
            GlassButtonBuiltinView {
                content: builtin.clone(),
                default_dark: self.style.is_dark(),
                disabled: self.disabled,
                icon_size,
                gap,
            }
            .into_child_view()
        } else if let Some(child) = &self.child {
            child.clone()
        } else {
            Padding::new(Insets::all(0.0)).unwrap().into_child_view()
        };

        let padded = Padding::new(self.padding)
            .expect("validated GlassButton padding")
            .child(inner_content);

        let surface: View = if self.glass_enabled && self.style.enabled {
            let mut spec = self.style.to_spec().glow(if self.disabled {
                GlassGlow::NONE
            } else {
                flex_out.glow
            });
            if self.selected && spec.tint.is_none() {
                spec = spec.tint(Some(Color::from_srgb_u8(64, 148, 255, 72)));
            }
            let glass_view = BackdropFilter::from_spec(spec)
                .border_radius(radius)
                .child(padded)
                .into_child_view();
            if cur.focused {
                DecoratedBox::new(
                    BoxDecoration::new()
                        .border(Border::all(focus_ring, 2.0).expect("valid focus ring"))
                        .border_radius(radius),
                )
                .child(glass_view)
                .into_child_view()
            } else {
                glass_view
            }
        } else {
            let dark = self.style.is_dark();
            let base_fill = self
                .opaque_fill
                .or(self.style.fallback_fill)
                .unwrap_or_else(|| default_opaque_fill(dark));
            let fill = if self.disabled {
                theme.button.disabled.background
            } else if cur.pressed {
                theme.button.pressed.background
            } else if self.selected {
                theme.button.selected.background
            } else if cur.hovered {
                theme.button.hovered.background
            } else {
                base_fill
            };
            let border = if cur.focused {
                Border::all(focus_ring, 2.0).expect("valid focus ring")
            } else {
                self.opaque_border
                    .or(self.style.fallback_border)
                    .unwrap_or_else(|| default_opaque_border(dark))
            };
            let deco = BoxDecoration::new()
                .try_paint(Paint::Solid(fill))
                .expect("valid opaque fill")
                .border(border)
                .border_radius(radius);
            DecoratedBox::new(deco).child(padded).into_child_view()
        };

        let transformed =
            Transform::scale_xy(flex_out.transform.scale_x, flex_out.transform.scale_y)
                .and_then(|tf| {
                    tf.with_translate(
                        flex_out.transform.translate_x,
                        flex_out.transform.translate_y,
                    )
                })
                .unwrap_or_else(|_| Transform::identity())
                .child(surface);

        let st_layout = state.clone();
        let observed = LayoutObserver::new(move |rect| {
            let mut next = *st_layout.read();
            if next.bounds != Some(rect) {
                next.bounds = Some(rect);
                st_layout.set(next);
            }
        })
        .child(transformed);

        View::new(
            GlassButtonInteractive {
                state,
                disabled: self.disabled,
                focus_handle: self.focus_handle,
                on_click: self.on_click.clone(),
            },
            vec![observed.into_child_view()],
            None,
        )
    }
}

struct GlassButtonInteractive {
    state: Signal<GlassButtonState>,
    disabled: bool,
    focus_handle: Option<FocusHandle>,
    on_click: Option<ClickHandler>,
}

impl AnyView for GlassButtonInteractive {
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

    fn accepts_pointer_boundaries(&self) -> bool {
        true
    }

    fn handle_event(&self, event: &UiEvent, ctx: &mut EventCtx, rect: Rect) -> EventHandled {
        if self.disabled {
            return EventHandled::Ignored;
        }
        match event {
            UiEvent::Pointer(pointer) => {
                let mut next = *self.state.read();
                let inside = rect.contains(pointer.position);
                match pointer.phase {
                    PointerPhase::Move => {
                        next.pointer_pos = pointer.position;
                        next.hovered = inside || next.pressed;
                        if next.pressed {
                            next.drag_delta = Point::new(
                                pointer.position.x - next.press_origin.x,
                                pointer.position.y - next.press_origin.y,
                            );
                        }
                        if next != *self.state.read() {
                            self.state.set(next);
                        }
                        if next.pressed {
                            EventHandled::Handled
                        } else {
                            EventHandled::Ignored
                        }
                    }
                    PointerPhase::Down if pointer.button == PointerButton::Left && inside => {
                        next.pressed = true;
                        next.hovered = true;
                        next.press_origin = pointer.position;
                        next.pointer_pos = pointer.position;
                        next.drag_delta = Point::ZERO;
                        ctx.capture_pointer(pointer.pointer_id);
                        ctx.request_focus_from_pointer();
                        self.state.set(next);
                        EventHandled::Handled
                    }
                    PointerPhase::Up if next.pressed => {
                        next.pressed = false;
                        next.hovered = inside;
                        next.pointer_pos = pointer.position;
                        next.drag_delta = Point::ZERO;
                        ctx.release_pointer(pointer.pointer_id);
                        self.state.set(next);
                        if inside && let Some(on_click) = &self.on_click {
                            on_click(ctx);
                        }
                        EventHandled::Handled
                    }
                    PointerPhase::Cancel => {
                        if next.pressed {
                            ctx.release_pointer(pointer.pointer_id);
                        }
                        next.pressed = false;
                        next.hovered = false;
                        next.drag_delta = Point::ZERO;
                        if next != *self.state.read() {
                            self.state.set(next);
                        }
                        EventHandled::Ignored
                    }
                    _ => EventHandled::Ignored,
                }
            }
            UiEvent::PointerBoundary(boundary) => {
                let mut next = *self.state.read();
                match boundary.kind {
                    PointerBoundaryKind::Enter => {
                        if !next.hovered {
                            next.hovered = true;
                            self.state.set(next);
                        }
                    }
                    PointerBoundaryKind::Leave => {
                        if next.hovered && !next.pressed {
                            next.hovered = false;
                            self.state.set(next);
                        }
                    }
                }
                EventHandled::Ignored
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
                let activate = matches!(key, Key::Enter | Key::NumpadEnter | Key::Space);
                if activate {
                    if let Some(on_click) = &self.on_click {
                        on_click(ctx);
                    }
                    EventHandled::Handled
                } else {
                    EventHandled::Ignored
                }
            }
            _ => EventHandled::Ignored,
        }
    }
}
