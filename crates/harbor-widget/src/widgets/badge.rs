use crate::construction::{ChildConstructionError, Children, SingleChild, WithChildren};
use crate::decoration::{Border, BorderRadius, BoxDecoration};
use crate::icon::LucideIcon;
use crate::layout::{Insets, LayoutConfigError};
use crate::scene::primitive::Color;
use crate::theme::ColorConfigError;
use crate::view::{BuildCx, Component, View};
use crate::widgets::{Icon, decorated_box::DecoratedBox, padding::Padding, text_label::TextLabel};

#[derive(Clone)]
enum BadgeContent {
    Text(String),
    Icon(LucideIcon),
    Child(View),
}

/// Compact rounded pill presenting status text, an icon, or a custom child.
#[derive(Clone)]
pub struct Badge {
    content: Option<BadgeContent>,
    decoration: Option<BoxDecoration>,
    foreground: Option<Color>,
    padding: Insets,
    icon_size: f32,
}

impl Default for Badge {
    fn default() -> Self {
        Self::new()
    }
}

impl Badge {
    pub fn new() -> Self {
        Self {
            content: None,
            decoration: None,
            foreground: None,
            padding: Insets {
                top: 1.0,
                right: 4.0,
                bottom: 1.0,
                left: 4.0,
            },
            icon_size: 12.0,
        }
    }

    pub fn text(label: impl Into<String>) -> Self {
        Self {
            content: Some(BadgeContent::Text(label.into())),
            ..Self::new()
        }
    }

    pub fn icon(icon: LucideIcon) -> Self {
        Self {
            content: Some(BadgeContent::Icon(icon)),
            ..Self::new()
        }
    }

    pub fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.content = Some(BadgeContent::Child(child.into_child_view()));
        self
    }

    pub fn decoration(mut self, decoration: BoxDecoration) -> Self {
        self.decoration = Some(decoration);
        self
    }

    pub fn foreground(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("Badge.foreground", color)?;
        self.foreground = Some(color);
        Ok(self)
    }

    pub fn padding(mut self, padding: impl Into<Insets>) -> Result<Self, LayoutConfigError> {
        let padding = padding.into();
        padding.validate()?;
        self.padding = padding;
        Ok(self)
    }

    pub fn icon_size(mut self, size: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("Badge.icon_size", size)?;
        self.icon_size = size;
        Ok(self)
    }

    fn default_decoration(foreground: Color) -> BoxDecoration {
        BoxDecoration::new()
            .try_color(Color {
                a: 0.14,
                ..foreground
            })
            .expect("valid default badge fill")
            .border_radius(BorderRadius::all(4.0).expect("valid default badge radius"))
    }

    /// Convenience helper for building a tinted badge decoration with optional border.
    pub fn tinted_decoration(
        foreground: Color,
        border: Option<Color>,
        radius: f32,
    ) -> Result<BoxDecoration, crate::DecorationError> {
        let mut decoration = BoxDecoration::new()
            .try_color(Color {
                a: 0.14,
                ..foreground
            })?
            .border_radius(BorderRadius::all(radius)?);
        if let Some(border_color) = border {
            decoration = decoration.border(Border::all(border_color, 1.0)?);
        }
        Ok(decoration)
    }
}

impl WithChildren for Badge {
    type Capability = SingleChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        let mut slot = None;
        children.into_single("Badge", &mut slot)?;
        self.content = slot.map(BadgeContent::Child);
        Ok(self)
    }
}

impl Component for Badge {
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
                Padding::new(self.padding).expect("validated badge padding") => {
                    if let Some(content) = &self.content {
                        match content {
                            BadgeContent::Text(text) => {
                                TextLabel::new(text.clone())
                                    .foreground(foreground)
                                    .expect("validated badge foreground");
                            }
                            BadgeContent::Icon(icon) => {
                                Icon::new(*icon)
                                    .size(self.icon_size)
                                    .expect("validated badge icon size")
                                    .foreground(foreground)
                                    .expect("validated badge foreground");
                            }
                            BadgeContent::Child(view) => {
                                view.clone();
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::scene::primitive::Primitive;
    use std::time::Instant;

    #[test]
    fn badge_renders_text_and_icon_variants() {
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(300, 120, 1.0));
        runtime.set_root(|_cx: &mut BuildCx| {
            crate::view! {
                crate::Row::new() => {
                    Badge::text("ERR").foreground(Color::RED).unwrap();
                    Badge::icon(LucideIcon::Check).foreground(Color::GREEN).unwrap();
                }
            }
        });
        runtime.update(Instant::now());
        let added = &runtime.pending_delta().unwrap().added;
        assert!(added.iter().any(|item| matches!(
            &item.primitive,
            Primitive::Text { text, color, .. } if text.as_ref() == "ERR" && *color == Color::RED
        )));
        assert!(added.iter().any(|item| matches!(
            item.primitive,
            Primitive::Icon { icon: LucideIcon::Check, color, .. } if color == Color::GREEN
        )));
    }

    #[test]
    fn empty_macro_block_clears_previous_badge_content() {
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(300, 120, 1.0));
        runtime.set_root(|_cx: &mut BuildCx| {
            crate::view! {
                Badge::text("OLD") => {}
            }
        });
        runtime.update(Instant::now());
        let added = &runtime.pending_delta().unwrap().added;
        assert!(
            !added
                .iter()
                .any(|item| matches!(&item.primitive, Primitive::Text { text, .. } if text.as_ref() == "OLD")),
            "empty view! block must clear prior BadgeContent per ADR 0080"
        );
    }
}
