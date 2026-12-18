use crate::TextEditingController;
use crate::scene::primitive::Color;
use crate::theme::ColorConfigError;
use crate::view::{BuildCx, Component, View};
use crate::widgets::{EditableText, FocusHandle};

/// Read-only text supporting keyboard/pointer selection and clipboard copy
/// without manual [`TextEditingController`] state synchronization.
#[derive(Clone)]
pub struct SelectableText {
    text: String,
    foreground: Option<Color>,
    focus_handle: Option<FocusHandle>,
    disabled: bool,
}

impl SelectableText {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            foreground: None,
            focus_handle: None,
            disabled: false,
        }
    }

    pub fn foreground(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("SelectableText.foreground", color)?;
        self.foreground = Some(color);
        Ok(self)
    }

    pub fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus_handle = Some(handle);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Component for SelectableText {
    fn build(&self, cx: &mut BuildCx) -> View {
        let controller = cx.use_state(|| TextEditingController::new(self.text.clone()));
        if controller.read().text() != self.text {
            controller.read().set_text(self.text.clone());
        }
        let foreground = self
            .foreground
            .unwrap_or(cx.theme().button.normal.foreground);
        let mut editor = EditableText::new(controller.read().clone())
            .read_only(true)
            .disabled(self.disabled)
            .foreground(foreground)
            .expect("validated selectable text foreground");
        if let Some(handle) = self.focus_handle {
            editor = editor.focus_handle(handle);
        }
        editor.build(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::event::{Key, KeyboardEvent, Modifiers, UiEvent};
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::signal::Signal;
    use std::time::Instant;

    #[test]
    fn selectable_text_stays_read_only_and_syncs_rebuilt_text() {
        let text = Signal::new("Initial value".to_owned());
        let focus = FocusHandle::new();
        let tracked = text.clone();
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(300, 80, 1.0));
        runtime.set_root(move |cx: &mut BuildCx| {
            cx.track(&tracked);
            SelectableText::new(tracked.read().clone())
                .focus_handle(focus)
                .build(cx)
        });
        runtime.request_focus(&focus);
        runtime.update(Instant::now());

        // Typing must not mutate read-only text.
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime("X".into())));
        runtime.update(Instant::now());
        assert_eq!(text.read().as_str(), "Initial value");

        // Ctrl+A / Ctrl+C still produces copy clipboard effect without editing.
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
            Key::Character('a'),
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
        )));
        let copy = runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
            Key::Character('c'),
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
        )));
        assert!(copy.clipboard.is_some());

        // External state change updates the displayed text.
        text.set("Updated value".to_owned());
        runtime.update(Instant::now());
        let delta = runtime.pending_delta().unwrap();
        assert!(
            delta
                .added
                .iter()
                .chain(&delta.modified)
                .any(|item| matches!(
                    &item.primitive,
                    crate::scene::primitive::Primitive::Text { text, .. } if text.as_ref() == "Updated value"
                ))
        );
    }
}
