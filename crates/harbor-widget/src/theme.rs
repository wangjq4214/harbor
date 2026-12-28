//! Semantic desktop theme tokens shared by widget controls.

use crate::layout::{LayoutConfigError, configuration::validate_scalar};
use crate::scene::primitive::Color;
use crate::widgets::InteractionState;

/// An ordinary solid color contained a non-finite RGBA component.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorConfigError {
    pub field: &'static str,
    pub color: Color,
}

impl std::fmt::Display for ColorConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} must have finite RGBA components; got {:?}",
            self.field, self.color
        )
    }
}

impl std::error::Error for ColorConfigError {}

pub(crate) fn validate_color(field: &'static str, color: Color) -> Result<(), ColorConfigError> {
    if color.is_finite() {
        Ok(())
    } else {
        Err(ColorConfigError { field, color })
    }
}

/// A field-specific error at a complete style/theme consumption boundary.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AppearanceError {
    Scalar {
        scope: &'static str,
        error: LayoutConfigError,
    },
    Color {
        scope: &'static str,
        error: ColorConfigError,
    },
}

impl AppearanceError {
    fn in_scope(self, scope: &'static str) -> Self {
        match self {
            Self::Scalar { error, .. } => Self::Scalar { scope, error },
            Self::Color { error, .. } => Self::Color { scope, error },
        }
    }
}

impl std::fmt::Display for AppearanceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Scalar { scope, error } => write!(f, "{scope}.{error}"),
            Self::Color { scope, error } => write!(f, "{scope}.{error}"),
        }
    }
}

impl std::error::Error for AppearanceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Scalar { error, .. } => Some(error),
            Self::Color { error, .. } => Some(error),
        }
    }
}

/// The colors used to draw one control state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlColors {
    pub background: Color,
    pub border: Color,
    pub foreground: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ControlBackdropKind {
    Legacy {
        sigma: f32,
        refraction: crate::EdgeRefraction,
        material: crate::BackdropMaterial,
    },
    Glass(crate::GlassSpec),
}

/// Validated, opt-in native backdrop for an interactive control surface.
/// Supports both legacy `BackdropMaterial` and native iOS 27 `GlassSpec` optics;
/// it does not change layout, hits or timing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlBackdrop {
    kind: ControlBackdropKind,
}

impl ControlBackdrop {
    pub fn new(
        sigma: f32,
        refraction: crate::EdgeRefraction,
        material: crate::BackdropMaterial,
    ) -> Result<Self, crate::DecorationError> {
        crate::BackdropFilter::new(sigma)?;
        Ok(Self {
            kind: ControlBackdropKind::Legacy {
                sigma,
                refraction,
                material,
            },
        })
    }

    /// Creates a native iOS 27 Liquid Glass backdrop using `spec`.
    pub const fn glass(spec: crate::GlassSpec) -> Self {
        Self {
            kind: ControlBackdropKind::Glass(spec),
        }
    }

    pub(crate) fn filter(self, radius: f32) -> crate::BackdropFilter {
        let border_radius = crate::BorderRadius::all(radius).expect("validated control radius");
        match self.kind {
            ControlBackdropKind::Legacy {
                sigma,
                refraction,
                material,
            } => crate::BackdropFilter::new(sigma)
                .expect("validated control backdrop")
                .border_radius(border_radius)
                .edge_refraction(refraction)
                .material(Some(material)),
            ControlBackdropKind::Glass(spec) => {
                crate::BackdropFilter::glass(spec).border_radius(border_radius)
            }
        }
    }

    pub(crate) fn primitive(
        self,
        rect: crate::layout::Rect,
        corner_radii: [f32; 4],
    ) -> crate::scene::primitive::Primitive {
        match self.kind {
            ControlBackdropKind::Legacy {
                sigma,
                refraction,
                material,
            } => crate::scene::primitive::Primitive::backdrop_material(
                rect,
                sigma,
                corner_radii,
                refraction,
                material,
            ),
            ControlBackdropKind::Glass(spec) => {
                crate::scene::primitive::Primitive::glass(rect, corner_radii, spec)
            }
        }
    }
}

/// Control dimensions, state colors and optional visual treatments.
#[derive(Clone, Debug, PartialEq)]
pub struct ControlStyle {
    pub min_height: f32,
    pub horizontal_padding: f32,
    pub icon_size: f32,
    pub border_width: f32,
    pub radius: f32,
    pub normal: ControlColors,
    pub hovered: ControlColors,
    pub pressed: ControlColors,
    pub selected: ControlColors,
    /// Optional native glass behind an enabled, unselected idle/pressed surface
    /// (and hovered when `hovered_backdrop` is `None`). `None` preserves flat controls.
    pub normal_backdrop: Option<ControlBackdrop>,
    /// Painted behind selected content, including hovered/pressed/disabled selection.
    /// None preserves ordinary flat controls. Supply translucent selected colors
    /// (and usually no border) to expose the material rather than cover its rim.
    pub selected_backdrop: Option<ControlBackdrop>,
    /// Optional native glass behind an enabled, hovered, unselected surface.
    pub hovered_backdrop: Option<ControlBackdrop>,
    /// Optional native glass behind an enabled, pressed, unselected surface.
    /// Falls back to `hovered_backdrop` when hovered, or `normal_backdrop` otherwise.
    pub pressed_backdrop: Option<ControlBackdrop>,
    /// When false, state resolution retains selection/hover/idle colors while pressed.
    /// This changes appearance only, not activation, capture, focus or disabled behavior.
    pub pressed_feedback: bool,
    pub disabled: ControlColors,
    pub focus_ring: Color,
}

/// The resolved visual state category for a control.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ControlVisualState {
    #[default]
    Normal,
    Hovered,
    Selected,
    Pressed,
    Disabled,
}

impl From<&InteractionState> for ControlVisualState {
    fn from(state: &InteractionState) -> Self {
        if state.disabled {
            Self::Disabled
        } else if state.pressed {
            Self::Pressed
        } else if state.selected {
            Self::Selected
        } else if state.hovered {
            Self::Hovered
        } else {
            Self::Normal
        }
    }
}

impl ControlStyle {
    /// Validates the complete raw input, including inactive state colors.
    /// Finite scalars may still overflow when combined during layout.
    pub fn validate(&self) -> Result<(), AppearanceError> {
        for (field, value) in [
            ("min_height", self.min_height),
            ("horizontal_padding", self.horizontal_padding),
            ("icon_size", self.icon_size),
            ("border_width", self.border_width),
            ("radius", self.radius),
        ] {
            validate_scalar(field, value).map_err(|error| AppearanceError::Scalar {
                scope: "ControlStyle",
                error,
            })?;
        }
        for (fields, colors) in [
            (
                ["normal.background", "normal.border", "normal.foreground"],
                self.normal,
            ),
            (
                ["hovered.background", "hovered.border", "hovered.foreground"],
                self.hovered,
            ),
            (
                ["pressed.background", "pressed.border", "pressed.foreground"],
                self.pressed,
            ),
            (
                [
                    "selected.background",
                    "selected.border",
                    "selected.foreground",
                ],
                self.selected,
            ),
            (
                [
                    "disabled.background",
                    "disabled.border",
                    "disabled.foreground",
                ],
                self.disabled,
            ),
        ] {
            for (field, color) in
                fields
                    .into_iter()
                    .zip([colors.background, colors.border, colors.foreground])
            {
                validate_color(field, color).map_err(|error| AppearanceError::Color {
                    scope: "ControlStyle",
                    error,
                })?;
            }
        }
        validate_color("focus_ring", self.focus_ring).map_err(|error| AppearanceError::Color {
            scope: "ControlStyle",
            error,
        })
    }

    /// Resolves colors for an explicit discrete state. To retain the nonpressed
    /// selection/hover/idle appearance with `pressed_feedback = false`, use `resolve_state`.
    pub fn resolve_visual_state(&self, state: ControlVisualState) -> ControlColors {
        match state {
            ControlVisualState::Disabled => self.disabled,
            ControlVisualState::Pressed => self.pressed,
            ControlVisualState::Selected => self.selected,
            ControlVisualState::Hovered => self.hovered,
            ControlVisualState::Normal => self.normal,
        }
    }

    /// Resolves the visual state for an interaction state snapshot.
    pub fn resolve_state(&self, state: &InteractionState) -> ControlColors {
        self.resolve_visual_state(ControlVisualState::from(&InteractionState {
            pressed: state.pressed && self.pressed_feedback,
            ..*state
        }))
    }

    /// Resolves the stable visual state precedence for a control.
    ///
    /// Prefer [`resolve_state`](Self::resolve_state) or [`resolve_visual_state`](Self::resolve_visual_state)
    /// to avoid positional boolean arguments.
    pub fn resolve(
        &self,
        disabled: bool,
        selected: bool,
        hovered: bool,
        pressed: bool,
    ) -> ControlColors {
        self.resolve_state(&InteractionState {
            disabled,
            selected,
            hovered,
            pressed,
            ..InteractionState::default()
        })
    }
}

/// Semantic colors for two-pane split dividers. Transparent colors keep the
/// gutter invisible (matching flat widget defaults) while opting into visible
/// divider hairlines when provided by a `ThemeProvider`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitDividerStyle {
    pub normal: Color,
    pub hovered: Color,
    pub active: Color,
    pub thickness: f32,
}

impl Default for SplitDividerStyle {
    fn default() -> Self {
        Self {
            normal: Color::TRANSPARENT,
            hovered: Color::TRANSPARENT,
            active: Color::TRANSPARENT,
            thickness: 1.0,
        }
    }
}

impl SplitDividerStyle {
    pub fn validate(&self) -> Result<(), AppearanceError> {
        validate_scalar("thickness", self.thickness).map_err(|error| AppearanceError::Scalar {
            scope: "SplitDividerStyle",
            error,
        })?;
        for (field, color) in [
            ("normal", self.normal),
            ("hovered", self.hovered),
            ("active", self.active),
        ] {
            validate_color(field, color).map_err(|error| AppearanceError::Color {
                scope: "SplitDividerStyle",
                error,
            })?;
        }
        Ok(())
    }
}

/// Visual style tokens for hover [`Tooltip`](crate::widgets::Tooltip) overlays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TooltipStyle {
    pub foreground: Color,
    pub background: crate::Paint,
    pub border: crate::Border,
    pub radius: f32,
    pub padding: crate::Insets,
    pub shadow: Option<crate::BoxShadow>,
    pub backdrop: Option<ControlBackdrop>,
}

impl Default for TooltipStyle {
    fn default() -> Self {
        Self {
            foreground: Color::WHITE,
            background: crate::Paint::Solid(Color {
                r: 0.25,
                g: 0.25,
                b: 0.25,
                a: 1.0,
            }),
            border: crate::Border::all(Color::TRANSPARENT, 0.0)
                .expect("valid default tooltip border"),
            radius: 4.0,
            padding: crate::Insets::all(8.0),
            shadow: None,
            backdrop: None,
        }
    }
}

impl TooltipStyle {
    /// Validates finite/non-negative scalars and finite colors at consumption boundaries.
    pub fn validate(&self) -> Result<(), AppearanceError> {
        for (field, value) in [
            ("radius", self.radius),
            ("padding.left", self.padding.left),
            ("padding.right", self.padding.right),
            ("padding.top", self.padding.top),
            ("padding.bottom", self.padding.bottom),
        ] {
            validate_scalar(field, value).map_err(|error| AppearanceError::Scalar {
                scope: "TooltipStyle",
                error,
            })?;
        }
        validate_color("foreground", self.foreground).map_err(|error| AppearanceError::Color {
            scope: "TooltipStyle",
            error,
        })?;
        if let crate::Paint::Solid(color) = self.background {
            validate_color("background", color).map_err(|error| AppearanceError::Color {
                scope: "TooltipStyle",
                error,
            })?;
        }
        Ok(())
    }
}

/// Theme values used by generic desktop controls.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub button: ControlStyle,
    pub icon_button: ControlStyle,
    pub divider: SplitDividerStyle,
    pub tooltip: TooltipStyle,
    pub spacing: f32,
    pub reduced_motion: bool,
}

impl Theme {
    /// Validates both control roles and spacing at the consumption boundary.
    pub fn validate(&self) -> Result<(), AppearanceError> {
        self.button
            .validate()
            .map_err(|error| error.in_scope("Theme.button"))?;
        self.icon_button
            .validate()
            .map_err(|error| error.in_scope("Theme.icon_button"))?;
        self.divider.validate()?;
        self.tooltip.validate()?;
        validate_scalar("spacing", self.spacing).map_err(|error| AppearanceError::Scalar {
            scope: "Theme",
            error,
        })
    }
}

impl Default for Theme {
    fn default() -> Self {
        let normal = ControlColors {
            background: Color {
                r: 0.25,
                g: 0.25,
                b: 0.25,
                a: 1.0,
            },
            border: Color {
                r: 0.5,
                g: 0.5,
                b: 0.5,
                a: 1.0,
            },
            foreground: Color::WHITE,
        };
        let button = ControlStyle {
            min_height: 32.0,
            horizontal_padding: 16.0,
            icon_size: 20.0,
            border_width: 1.0,
            radius: 4.0,
            normal,
            normal_backdrop: None,
            selected_backdrop: None,
            hovered_backdrop: None,
            pressed_backdrop: None,
            pressed_feedback: true,
            hovered: ControlColors {
                background: Color {
                    r: 0.35,
                    g: 0.35,
                    b: 0.35,
                    a: 1.0,
                },
                ..normal
            },
            pressed: ControlColors {
                background: Color {
                    r: 0.15,
                    g: 0.15,
                    b: 0.15,
                    a: 1.0,
                },
                ..normal
            },
            selected: ControlColors {
                background: Color {
                    r: 0.28,
                    g: 0.38,
                    b: 0.58,
                    a: 1.0,
                },
                border: Color {
                    r: 0.45,
                    g: 0.65,
                    b: 1.0,
                    a: 1.0,
                },
                ..normal
            },
            disabled: ControlColors {
                background: Color {
                    r: 0.18,
                    g: 0.18,
                    b: 0.18,
                    a: 1.0,
                },
                border: Color {
                    r: 0.3,
                    g: 0.3,
                    b: 0.3,
                    a: 1.0,
                },
                foreground: Color {
                    r: 0.55,
                    g: 0.55,
                    b: 0.55,
                    a: 1.0,
                },
            },
            focus_ring: Color {
                r: 0.4,
                g: 0.6,
                b: 1.0,
                a: 1.0,
            },
        };
        let icon_button = ControlStyle {
            min_height: 28.0,
            horizontal_padding: 6.0,
            icon_size: 18.0,
            radius: 4.0,
            ..button.clone()
        };
        Self {
            button,
            icon_button,
            divider: SplitDividerStyle {
                normal: Color::TRANSPARENT,
                hovered: Color::TRANSPARENT,
                active: Color::TRANSPARENT,
                thickness: 1.0,
            },
            tooltip: TooltipStyle::default(),
            spacing: 8.0,
            reduced_motion: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_resolve_matches_state_precedence_for_all_flag_combinations() {
        let style = Theme::default().button;
        for flags in 0..16 {
            let disabled = flags & 1 != 0;
            let selected = flags & 2 != 0;
            let hovered = flags & 4 != 0;
            let pressed = flags & 8 != 0;
            let expected = if disabled {
                style.disabled
            } else if pressed {
                style.pressed
            } else if selected {
                style.selected
            } else if hovered {
                style.hovered
            } else {
                style.normal
            };
            assert_eq!(
                style.resolve(disabled, selected, hovered, pressed),
                expected
            );
        }
    }

    #[test]
    fn suppressing_pressed_feedback_retains_the_nonpressed_appearance_for_all_states() {
        let mut style = Theme::default().button;
        assert!(
            style.pressed_feedback,
            "ordinary controls retain pressed feedback"
        );
        assert!(style.hovered_backdrop.is_none());
        style.pressed_feedback = false;
        for flags in 0..8 {
            let state = InteractionState {
                disabled: flags & 1 != 0,
                selected: flags & 2 != 0,
                hovered: flags & 4 != 0,
                pressed: true,
                ..Default::default()
            };
            let expected = if state.disabled {
                style.disabled
            } else if state.selected {
                style.selected
            } else if state.hovered {
                style.hovered
            } else {
                style.normal
            };
            assert_eq!(style.resolve_state(&state), expected);
            assert_eq!(
                style.resolve(state.disabled, state.selected, state.hovered, true),
                expected
            );
            assert!(
                state.pressed,
                "appearance must not rewrite the interaction snapshot"
            );
        }
    }

    #[test]
    fn control_visual_state_precedence() {
        let theme = Theme::default();
        let style = &theme.button;

        // Normal when idle
        let idle = InteractionState::default();
        assert_eq!(style.resolve_state(&idle), style.normal);
        assert_eq!(ControlVisualState::from(&idle), ControlVisualState::Normal);

        // Hovered
        let hovered = InteractionState {
            hovered: true,
            ..idle
        };
        assert_eq!(style.resolve_state(&hovered), style.hovered);
        assert_eq!(
            ControlVisualState::from(&hovered),
            ControlVisualState::Hovered
        );

        // Selected beats hovered
        let selected = InteractionState {
            selected: true,
            hovered: true,
            ..idle
        };
        assert_eq!(style.resolve_state(&selected), style.selected);
        assert_eq!(
            ControlVisualState::from(&selected),
            ControlVisualState::Selected
        );

        // Pressed beats selected and hovered
        let pressed = InteractionState {
            pressed: true,
            selected: true,
            hovered: true,
            ..idle
        };
        assert_eq!(style.resolve_state(&pressed), style.pressed);
        assert_eq!(
            ControlVisualState::from(&pressed),
            ControlVisualState::Pressed
        );

        // Disabled beats all
        let disabled = InteractionState {
            disabled: true,
            pressed: true,
            selected: true,
            hovered: true,
            ..idle
        };
        assert_eq!(style.resolve_state(&disabled), style.disabled);
        assert_eq!(
            ControlVisualState::from(&disabled),
            ControlVisualState::Disabled
        );
    }
}
