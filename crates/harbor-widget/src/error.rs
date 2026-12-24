//! Unified configuration error type for composable `?` propagation across
//! `harbor-widget` builders and validation boundaries.

use crate::construction::ChildConstructionError;
use crate::decoration::DecorationError;
use crate::layout::LayoutConfigError;
use crate::paint::GradientError;
use crate::theme::{AppearanceError, ColorConfigError};
use std::error::Error;
use std::fmt;

/// Unified error returned when validating widget configuration, styling,
/// decoration, theme, or child-cardinality inputs.
///
/// Specialized domain error types convert into `ConfigError` via `From` so
/// callers can chain fallible widget builders with a single `?`.
#[derive(Clone, Debug, PartialEq)]
pub enum ConfigError {
    Layout(LayoutConfigError),
    Color(ColorConfigError),
    Decoration(DecorationError),
    Gradient(GradientError),
    Appearance(AppearanceError),
    Child(ChildConstructionError),
    /// A numeric field violated a domain-specific range rule.
    Range {
        field: &'static str,
        rule: &'static str,
        value: f32,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Layout(error) => error.fmt(f),
            Self::Color(error) => error.fmt(f),
            Self::Decoration(error) => error.fmt(f),
            Self::Gradient(error) => error.fmt(f),
            Self::Appearance(error) => error.fmt(f),
            Self::Child(error) => error.fmt(f),
            Self::Range { field, rule, value } => {
                write!(f, "{field} must be {rule}; got {value}")
            }
        }
    }
}

impl Error for ConfigError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Layout(error) => Some(error),
            Self::Color(error) => Some(error),
            Self::Decoration(error) => Some(error),
            Self::Gradient(error) => Some(error),
            Self::Appearance(error) => Some(error),
            Self::Child(error) => Some(error),
            Self::Range { .. } => None,
        }
    }
}

impl From<LayoutConfigError> for ConfigError {
    fn from(error: LayoutConfigError) -> Self {
        Self::Layout(error)
    }
}

impl From<ColorConfigError> for ConfigError {
    fn from(error: ColorConfigError) -> Self {
        Self::Color(error)
    }
}

impl From<DecorationError> for ConfigError {
    fn from(error: DecorationError) -> Self {
        Self::Decoration(error)
    }
}

impl From<GradientError> for ConfigError {
    fn from(error: GradientError) -> Self {
        Self::Gradient(error)
    }
}

impl From<AppearanceError> for ConfigError {
    fn from(error: AppearanceError) -> Self {
        Self::Appearance(error)
    }
}

impl From<ChildConstructionError> for ConfigError {
    fn from(error: ChildConstructionError) -> Self {
        Self::Child(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::construction::ChildCardinality;
    use crate::decoration::BorderRadius;
    use crate::layout::Insets;
    use crate::paint::{GradientStop, LinearGradient};
    use crate::scene::primitive::Color;
    use crate::theme::Theme;
    use crate::widgets::notification_card::NotificationCardStyle;
    use crate::widgets::{Button, Column, SizedBox};

    #[test]
    fn specialized_errors_convert_into_config_error_via_question_mark() {
        let layout_err: Result<(), ConfigError> = (|| {
            SizedBox::width(-1.0)?;
            Ok(())
        })();
        assert!(matches!(layout_err, Err(ConfigError::Layout(_))));

        let color_err: Result<(), ConfigError> = (|| {
            Column::new().background(Color {
                r: f32::NAN,
                ..Color::WHITE
            })?;
            Ok(())
        })();
        assert!(matches!(color_err, Err(ConfigError::Color(_))));

        let decoration_err: Result<(), ConfigError> = (|| {
            BorderRadius::all(-2.0)?;
            Ok(())
        })();
        assert!(matches!(decoration_err, Err(ConfigError::Decoration(_))));

        let gradient_err: Result<(), ConfigError> = (|| {
            LinearGradient::new(
                crate::Point::ZERO,
                crate::Point::ZERO,
                &[
                    GradientStop::new(0.0, Color::RED),
                    GradientStop::new(1.0, Color::BLUE),
                ],
            )?;
            Ok(())
        })();
        assert!(matches!(gradient_err, Err(ConfigError::Gradient(_))));

        let appearance_err: Result<(), ConfigError> = (|| {
            let theme = Theme {
                spacing: -1.0,
                ..Theme::default()
            };
            theme.validate()?;
            Ok(())
        })();
        assert!(matches!(appearance_err, Err(ConfigError::Appearance(_))));

        let child_err: Result<(), ConfigError> = (|| {
            let _ = Button::new();
            Err(ChildConstructionError::too_many(
                "Button",
                ChildCardinality::Single,
                2,
            ))?;
            Ok(())
        })();
        assert!(matches!(child_err, Err(ConfigError::Child(_))));
    }

    #[test]
    fn notification_card_style_reports_config_error_with_stable_message() {
        let style = NotificationCardStyle {
            max_width: 0.0,
            ..Default::default()
        };
        let err = style.validate().unwrap_err();
        assert!(matches!(err, ConfigError::Range { .. }));
        assert_eq!(
            err.to_string(),
            "NotificationCardStyle.max_width must be finite and strictly positive; got 0"
        );
    }

    #[test]
    fn insets_converts_from_scalar_f32() {
        assert_eq!(Insets::from(8.0), Insets::all(8.0));
    }
}
