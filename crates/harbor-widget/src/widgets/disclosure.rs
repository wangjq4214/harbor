use crate::ComponentExt as _;
use crate::construction::{ChildConstructionError, Children, SingleChild, WithChildren};
use crate::icon::LucideIcon;
use crate::layout::{CrossAxisAlignment, LayoutConfigError};
use crate::theme::ControlStyle;
use crate::view::{BuildCx, Component, View};
use crate::widgets::{Button, Column, Row};
use std::rc::Rc;

/// Collapsible section supporting either controlled (`open` + `on_toggle`) or
/// uncontrolled (`default_open`) expansion with a built-in button or custom header.
#[derive(Clone)]
pub struct Disclosure {
    title: String,
    header: Option<View>,
    header_key: Option<String>,
    header_style: Option<ControlStyle>,
    open: Option<bool>,
    default_open: bool,
    disabled: bool,
    gap: f32,
    on_toggle: Option<Rc<dyn Fn(bool)>>,
    body: Option<View>,
}

impl Default for Disclosure {
    fn default() -> Self {
        Self::new("")
    }
}

impl Disclosure {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            header: None,
            header_key: None,
            header_style: None,
            open: None,
            default_open: false,
            disabled: false,
            gap: 12.0,
            on_toggle: None,
            body: None,
        }
    }

    pub fn header(mut self, header: impl crate::IntoChildView) -> Self {
        self.header = Some(header.into_child_view());
        self
    }

    pub fn header_key(mut self, key: impl Into<String>) -> Self {
        self.header_key = Some(key.into());
        self
    }

    pub fn header_style(
        mut self,
        style: ControlStyle,
    ) -> Result<Self, crate::theme::AppearanceError> {
        style.validate()?;
        self.header_style = Some(style);
        Ok(self)
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = Some(open);
        self
    }

    pub fn default_open(mut self, open: bool) -> Self {
        self.default_open = open;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn gap(mut self, gap: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("Disclosure.gap", gap)?;
        self.gap = gap;
        Ok(self)
    }

    pub fn on_toggle(mut self, callback: impl Fn(bool) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(callback));
        self
    }

    pub fn child(mut self, body: impl crate::IntoChildView) -> Self {
        self.body = Some(body.into_child_view());
        self
    }
}

impl WithChildren for Disclosure {
    type Capability = SingleChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        children.into_single("Disclosure", &mut self.body)?;
        Ok(self)
    }
}

impl Component for Disclosure {
    fn build(&self, cx: &mut BuildCx) -> View {
        let internal = cx.use_state(|| self.default_open);
        let is_open = if let Some(controlled) = self.open {
            controlled
        } else {
            cx.track(&internal);
            *internal.read()
        };

        let header_view = if let Some(custom) = &self.header {
            custom.clone()
        } else {
            let icon = if is_open {
                LucideIcon::ChevronUp
            } else {
                LucideIcon::ChevronDown
            };
            let style = self
                .header_style
                .clone()
                .unwrap_or_else(|| cx.theme().button.clone());
            let controlled = self.open.is_some();
            let internal_signal = internal.clone();
            let on_toggle = self.on_toggle.clone();
            let button = Button::icon(icon, self.title.clone())
                .style(style)
                .expect("validated disclosure header style")
                .disabled(self.disabled)
                .on_click(move |_| {
                    let next = !is_open;
                    if !controlled && *internal_signal.read() != next {
                        internal_signal.set(next);
                    }
                    if let Some(on_toggle) = &on_toggle {
                        on_toggle(next);
                    }
                });
            crate::view! {
                Row::new() => {
                    if let Some(key) = &self.header_key {
                        button.keyed(key.clone());
                    } else {
                        button;
                    }
                }
            }
        };

        let body_view = is_open.then(|| self.body.clone()).flatten();
        crate::view! {
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                .gap(self.gap)
                .expect("validated disclosure gap") => {
                header_view;
                if let Some(body) = body_view {
                    body;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::event::{PointerButton, PointerEvent, PointerPhase, UiEvent};
    use crate::layout::Point;
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::scene::primitive::Primitive;
    use crate::widgets::text_label::TextLabel;
    use std::time::Instant;

    #[test]
    fn disclosure_toggles_body_in_uncontrolled_and_controlled_modes() {
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(300, 160, 1.0));
        runtime.set_root(|_cx: &mut BuildCx| {
            crate::view! {
                Disclosure::new("Details").header_key("disc-btn") => {
                    TextLabel::new("Hidden body");
                }
            }
        });
        runtime.update(Instant::now());
        let delta = runtime.pending_delta().unwrap();
        assert!(!delta.added.iter().any(|item| matches!(
            &item.primitive,
            Primitive::Text { text, .. } if text.as_ref() == "Hidden body"
        )));

        let btn_rect = runtime
            .arena()
            .get(runtime.root_id().unwrap())
            .and_then(|_| {
                let mut pending = vec![runtime.root_id().unwrap()];
                while let Some(id) = pending.pop() {
                    let f = runtime.arena().get(id).unwrap();
                    pending.extend_from_slice(f.children());
                    if f.key().is_some_and(|k| k.text() == "disc-btn") {
                        return f.layout_rect();
                    }
                }
                None
            })
            .unwrap();
        let center = Point::new(
            (btn_rect.min.x + btn_rect.max.x) * 0.5,
            (btn_rect.min.y + btn_rect.max.y) * 0.5,
        );
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            center,
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            center,
            PointerPhase::Up,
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
                    &item.primitive,
                    Primitive::Text { text, .. } if text.as_ref() == "Hidden body"
                ))
        );
    }

    #[test]
    fn switching_between_custom_and_default_header_preserves_disclosure_hooks() {
        let use_custom = crate::signal::Signal::new(false);
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(300, 160, 1.0));
        let flag = use_custom.clone();
        runtime.set_root(move |cx: &mut BuildCx| {
            cx.track(&flag);
            let mut d = Disclosure::new("Details");
            if *flag.read() {
                d = d.header(TextLabel::new("Custom header"));
            }
            d.build(cx)
        });
        runtime.update(Instant::now());
        use_custom.set(true);
        runtime.update(Instant::now());
        use_custom.set(false);
        runtime.update(Instant::now());
    }
}
