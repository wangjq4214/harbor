use crate::icon::LucideIcon;
use crate::input::event_ctx::EventCtx;
use crate::scene::primitive::Color;
use crate::theme::ControlStyle;
use crate::view::{BuildCx, Component, View};
use crate::widgets::focus::FocusHandle;
use crate::widgets::icon::Icon;
use crate::widgets::interactive_region::{InteractionState, InteractiveRegion};
use std::rc::Rc;

type ClickCallback = Rc<dyn Fn(&mut EventCtx)>;
type ColorCallback = Rc<dyn Fn(&InteractionState) -> Color>;

/// Compact icon control with the same interaction semantics as [`crate::widgets::Button`].
///
/// The control binds focus, activation, disabled, and selected behavior through an
/// [`InteractiveRegion`] and renders a display-only [`Icon`] as its only child, so the
/// artwork never depends on terminal text metrics or an installed icon font. The
/// accessible label is retained for integrations and test inspection; it is never
/// painted as text.
#[derive(Clone)]
pub struct IconButton {
    icon: LucideIcon,
    label: String,
    on_click: Option<ClickCallback>,
    disabled: bool,
    focusable: bool,
    focus_handle: Option<FocusHandle>,
    selected: bool,
    style: Option<ControlStyle>,
    icon_size: Option<f32>,
    color: Option<ColorCallback>,
}

impl IconButton {
    pub fn new(icon: LucideIcon, label: impl Into<String>) -> Self {
        Self {
            icon,
            label: label.into(),
            on_click: None,
            disabled: false,
            focusable: true,
            focus_handle: None,
            selected: false,
            style: None,
            icon_size: None,
            color: None,
        }
    }

    /// Runs on the UI thread with local captures and existing activation timing.
    pub fn on_click(mut self, handler: impl Fn(&mut EventCtx) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// Assigns the existing interactive region a stable focus identity.
    pub fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus_handle = Some(handle);
        self
    }

    /// Opts out of focus and Tab traversal while keeping pointer activation.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Overrides the inherited `theme.icon_button` control style.
    pub fn style(mut self, style: ControlStyle) -> Result<Self, crate::theme::AppearanceError> {
        style.validate()?;
        self.style = Some(style);
        Ok(self)
    }

    /// Overrides the resolved style's `icon_size` in logical pixels.
    /// Zero is legal; negative or non-finite sizes are rejected.
    pub fn icon_size(mut self, size: f32) -> Result<Self, crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar("IconButton.icon_size", size)?;
        self.icon_size = Some(size);
        Ok(self)
    }

    /// Replaces the state-resolved style foreground as the icon tint.
    ///
    /// The callback receives this control's retained interaction state, so callers can
    /// express appearance rules a [`ControlStyle`] cannot, such as an enclosing row's
    /// visibility or keyboard focus. Each consumed result must have finite RGBA
    /// components; an invalid result panics with the field name, without fallback.
    pub fn foreground_with(mut self, color: impl Fn(&InteractionState) -> Color + 'static) -> Self {
        self.color = Some(Rc::new(color));
        self
    }

    /// Text label retained for accessibility integrations and test inspection.
    ///
    /// The label is never painted; the control renders its icon only.
    pub fn get_label(&self) -> &str {
        &self.label
    }
}

impl Component for IconButton {
    fn build(&self, cx: &mut BuildCx) -> View {
        let style = self
            .style
            .clone()
            .unwrap_or_else(|| cx.theme().icon_button.clone());
        let mut region = InteractiveRegion::new()
            .style(style.clone())
            .expect("validated icon-button style")
            .centered()
            .focusable(self.focusable)
            .disabled(self.disabled)
            .selected(self.selected);
        if let Some(handle) = self.focus_handle {
            region = region.focus_handle(handle);
        }
        if let Some(callback) = &self.on_click {
            let callback = callback.clone();
            region = region.on_activate(move |ctx| callback(ctx));
        }
        let icon = self.icon;
        let size = self.icon_size.unwrap_or(style.icon_size);
        let color = self.color.clone();
        region
            .child_with(move |cx, state| {
                let tint = color.as_ref().map_or_else(
                    || style.resolve_state(&state).foreground,
                    |color| color(&state),
                );
                crate::theme::validate_color("IconButton.foreground_with", tint)
                    .unwrap_or_else(|error| panic!("{error}"));
                Icon::new(icon)
                    .size(size)
                    .expect("validated icon size")
                    .foreground(tint)
                    .expect("validated icon foreground")
                    .build(cx)
            })
            .build(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::event::{
        Key, KeyboardEvent, Modifiers, PointerButton, PointerEvent, PointerPhase, UiEvent,
    };
    use crate::layout::Point;
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::scene::primitive::Primitive;
    use crate::widgets::{Focus, FocusHandle, Row};
    use std::cell::Cell;
    use std::time::Instant;

    #[test]
    fn non_focusable_icon_button_skips_tab_and_paints_full_hitbox_backdrop() {
        use crate::{BackdropMaterial, BackdropRim, BackdropTone, ControlBackdrop, EdgeRefraction};
        let material = BackdropMaterial::new(
            4.0,
            -0.1,
            BackdropTone {
                offset: 0.0,
                slope: 1.0,
                quadratic: 0.0,
                saturation: 1.02,
            },
            BackdropRim {
                highlight: 0.3,
                shade: 0.22,
            },
        )
        .unwrap();
        let hover = ControlBackdrop::new(2.0, EdgeRefraction::default(), material).unwrap();
        let pressed = ControlBackdrop::new(5.0, EdgeRefraction::default(), material).unwrap();
        let first_focus = FocusHandle::new();
        let clicked = Rc::new(Cell::new(0));
        let clicked_cb = clicked.clone();
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(200, 100, 1.0));
        runtime.set_root(move |cx: &mut BuildCx| {
            let mut style = cx.theme().icon_button.clone();
            style.min_height = 32.0;
            style.icon_size = 18.0;
            style.horizontal_padding = 7.0;
            style.radius = 12.0;
            style.hovered_backdrop = Some(hover);
            style.pressed_backdrop = Some(pressed);
            let clicked_cb = clicked_cb.clone();
            crate::view! {
                Row::new() => {
                    Focus::new().focus_handle(first_focus) => {
                        IconButton::new(LucideIcon::Plus, "First");
                    }
                    IconButton::new(LucideIcon::X, "Skip")
                        .focusable(false)
                        .style(style)
                        .unwrap()
                        .on_click(move |_| clicked_cb.set(clicked_cb.get() + 1));
                }
            }
        });
        runtime.request_focus(&first_focus);
        runtime.update(Instant::now());
        let initial_focus = runtime.input().focused();
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
            Key::Tab,
            Modifiers::default(),
        )));
        runtime.update(Instant::now());
        assert_eq!(runtime.input().focused(), initial_focus);

        // Hover padding near left edge of the second 32x32 button.
        let button_x = 30.0 + 1.0; // first button is 18 + 12 = 30px wide
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(button_x, 16.0),
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )));
        runtime.update(Instant::now());
        let delta = runtime.pending_delta().unwrap();
        assert!(delta.added.iter().chain(&delta.modified).any(|item| matches!(
            item.primitive,
            Primitive::Backdrop { rect, sigma: 2.0, corner_radii, material: Some(_), .. }
                if rect.size().width == 32.0 && rect.size().height == 32.0 && corner_radii == [12.0; 4]
        )));

        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(button_x, 16.0),
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        runtime.update(Instant::now());
        let delta = runtime.pending_delta().unwrap();
        assert!(
            delta
                .added
                .iter()
                .chain(&delta.modified)
                .any(|item| matches!(
                    item.primitive,
                    Primitive::Backdrop {
                        sigma: 5.0,
                        material: Some(_),
                        ..
                    }
                ))
        );

        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(button_x, 16.0),
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )));
        runtime.update(Instant::now());
        assert_eq!(clicked.get(), 1);
    }
}
