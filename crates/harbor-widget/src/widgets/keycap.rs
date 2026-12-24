use crate::decoration::{Border, BorderRadius, BoxDecoration};
use crate::layout::{Insets, LayoutConfigError};
use crate::scene::primitive::Color;
use crate::theme::ColorConfigError;
use crate::view::{BuildCx, Component, View};
use crate::widgets::{
    KeyChord, Row, decorated_box::DecoratedBox, padding::Padding, text_label::TextLabel,
};

/// Single keycap pill rendering a formatted key label inside a rounded border.
#[derive(Clone)]
pub struct Keycap {
    label: String,
    decoration: Option<BoxDecoration>,
    foreground: Option<Color>,
    padding: Insets,
}

impl Keycap {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            decoration: None,
            foreground: None,
            padding: Insets {
                top: 1.0,
                right: 2.0,
                bottom: 1.0,
                left: 2.0,
            },
        }
    }

    pub fn decoration(mut self, decoration: BoxDecoration) -> Self {
        self.decoration = Some(decoration);
        self
    }

    pub fn foreground(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("Keycap.foreground", color)?;
        self.foreground = Some(color);
        Ok(self)
    }

    pub fn padding(mut self, padding: impl Into<Insets>) -> Result<Self, LayoutConfigError> {
        let padding = padding.into();
        padding.validate()?;
        self.padding = padding;
        Ok(self)
    }

    fn default_decoration(foreground: Color) -> BoxDecoration {
        BoxDecoration::new()
            .try_color(Color {
                a: 0.06,
                ..foreground
            })
            .expect("valid default keycap fill")
            .border(
                Border::all(
                    Color {
                        a: 0.25,
                        ..foreground
                    },
                    1.0,
                )
                .expect("valid default keycap border"),
            )
            .border_radius(BorderRadius::all(4.0).expect("valid default keycap radius"))
    }
}

impl Component for Keycap {
    fn build(&self, cx: &mut BuildCx) -> View {
        let foreground = self
            .foreground
            .unwrap_or(cx.theme().button.normal.foreground);
        let decoration = self
            .decoration
            .clone()
            .unwrap_or_else(|| Self::default_decoration(foreground));
        crate::view! {
            DecoratedBox::new(decoration) => {
                Padding::new(self.padding).expect("validated keycap padding") => {
                    TextLabel::new(self.label.clone())
                        .foreground(foreground)
                        .expect("validated keycap foreground");
                }
            }
        }
    }
}

/// Horizontal row of [`Keycap`] badges formatting a [`KeyChord`].
#[derive(Clone)]
pub struct ShortcutBadge {
    chord: KeyChord,
    decoration: Option<BoxDecoration>,
    foreground: Option<Color>,
    padding: Insets,
    gap: f32,
}

impl ShortcutBadge {
    pub fn new(chord: KeyChord) -> Self {
        Self {
            chord,
            decoration: None,
            foreground: None,
            padding: Insets {
                top: 1.0,
                right: 2.0,
                bottom: 1.0,
                left: 2.0,
            },
            gap: 4.0,
        }
    }

    pub fn decoration(mut self, decoration: BoxDecoration) -> Self {
        self.decoration = Some(decoration);
        self
    }

    pub fn foreground(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("ShortcutBadge.foreground", color)?;
        self.foreground = Some(color);
        Ok(self)
    }

    pub fn padding(mut self, padding: impl Into<Insets>) -> Result<Self, LayoutConfigError> {
        let padding = padding.into();
        padding.validate()?;
        self.padding = padding;
        Ok(self)
    }

    pub fn gap(mut self, gap: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("ShortcutBadge.gap", gap)?;
        self.gap = gap;
        Ok(self)
    }
}

impl Component for ShortcutBadge {
    fn build(&self, cx: &mut BuildCx) -> View {
        let parts = self.chord.display_parts();
        let foreground = self
            .foreground
            .unwrap_or(cx.theme().button.normal.foreground);
        let decoration = self
            .decoration
            .clone()
            .unwrap_or_else(|| Keycap::default_decoration(foreground));
        crate::view! {
            Row::new().gap(self.gap).expect("validated shortcut badge gap") => {
                for part in parts {
                    Keycap::new(part)
                        .decoration(decoration.clone())
                        .foreground(foreground)
                        .expect("validated shortcut badge foreground")
                        .padding(self.padding)
                        .expect("validated shortcut badge padding");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::event::{Key, Modifiers};
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::scene::primitive::Primitive;
    use std::time::Instant;

    #[test]
    fn shortcut_badge_renders_keycaps_for_chord_parts() {
        let chord = KeyChord::new(
            Key::Character('k'),
            Modifiers {
                ctrl: true,
                shift: true,
                ..Modifiers::default()
            },
        );
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(400, 120, 1.0));
        runtime.set_root(move |_cx: &mut BuildCx| {
            crate::view! {
                ShortcutBadge::new(chord);
            }
        });
        runtime.update(Instant::now());
        let added = &runtime.pending_delta().unwrap().added;
        let texts: Vec<&str> = added
            .iter()
            .filter_map(|item| match &item.primitive {
                Primitive::Text { text, .. } => Some(text.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["Ctrl", "Shift", "K"]);
        let borders = added
            .iter()
            .filter(|item| matches!(item.primitive, Primitive::Border { .. }))
            .count();
        assert_eq!(borders, 3);
    }
}
