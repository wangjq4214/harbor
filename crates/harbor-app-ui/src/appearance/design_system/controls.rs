#[cfg(test)]
use harbor_app::workspace::ResolvedAppearance;
use harbor_app::workspace::ResolvedAppearancePreset;
use harbor_widget::{
    prelude::{
        Border, BorderRadius, BoxDecoration, BuildCx, CrossAxisAlignment, DecoratedBox, Icon,
        Insets, LucideIcon, Padding, Row, TextLabel, View,
    },
    style::{Color, ControlColors, ControlStyle},
};

use super::tokens::{
    BORDER_EMPHASIS, BORDER_HAIRLINE, BORDER_HIGH_CONTRAST, BORDER_NONE, BUTTON_HEIGHT,
    BUTTON_HORIZONTAL_PADDING, BUTTON_RADIUS, CONTROL_HEIGHT, ICON_LABEL_GAP_COMPACT, ICON_LG,
    ICON_MD, ICON_XS, INPUT_RADIUS, KEYCAP_RADIUS, ProductTokens, RAIL_ROW_RADIUS, SPACE_1,
    SPACE_2, colors, full_pill_radius, neutral_white, rgb, rgba,
};

/// Ordered semantic typography hierarchy across all Harbor chrome and overlays.
#[allow(dead_code)] // Expanded roles are consumed by T0002–T0004 migrations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextRole {
    Display,
    Title,
    Section,
    Heading,
    Body,
    Label,
    Supporting,
    Numeric,
    Caption,
    Keycap,
    MonoBadge,
    Micro,
    Warning,
    Error,
}

impl TextRole {
    pub(crate) const fn scale(self) -> f32 {
        match self {
            Self::Display => 1.6,
            Self::Title => 1.35,
            Self::Section | Self::Heading => 1.15,
            Self::Body => 1.0,
            Self::Label => 0.95,
            Self::Supporting | Self::Numeric | Self::Warning | Self::Error => 0.90,
            Self::Caption => 0.85,
            Self::Keycap | Self::MonoBadge => 0.80,
            Self::Micro => 0.78,
        }
    }

    pub(crate) const fn foreground(self, tokens: &ProductTokens) -> Color {
        match self {
            Self::Display
            | Self::Title
            | Self::Section
            | Self::Heading
            | Self::Body
            | Self::Label
            | Self::Numeric => tokens.foreground,
            Self::Supporting | Self::Caption | Self::Keycap | Self::MonoBadge => tokens.secondary,
            Self::Micro => tokens.muted,
            Self::Warning => tokens.warning,
            Self::Error => tokens.status_error,
        }
    }
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn text(value: impl Into<String>, role: TextRole) -> TextLabel {
    text_with_tokens(
        value,
        role,
        &ProductTokens::resolve(ResolvedAppearance::default()),
    )
}

pub(crate) fn text_with_tokens(
    value: impl Into<String>,
    role: TextRole,
    tokens: &ProductTokens,
) -> TextLabel {
    TextLabel::new(value)
        .wrap()
        .scale(role.scale())
        .unwrap()
        .foreground(role.foreground(tokens))
        .unwrap()
}

/// Numeric readout helper using `TextRole::Numeric`.
///
/// Note: `harbor_widget::TextLabel` does not yet expose OpenType tabular-numeral (`tnum`)
/// or per-label font-family selection; once available in `harbor-widget`, enable it here.
#[allow(dead_code)] // Consumed by T0003 overlay/HUD migrations.
pub(crate) fn numeric_readout_with_tokens(
    value: impl Into<String>,
    tokens: &ProductTokens,
) -> TextLabel {
    TextLabel::new(value)
        .scale(TextRole::Numeric.scale())
        .unwrap()
        .foreground(TextRole::Numeric.foreground(tokens))
        .unwrap()
}

#[allow(dead_code)] // Expanded roles are consumed by T0002–T0004 migrations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlRole {
    Primary,
    Secondary,
    Danger,
    Quiet,
    Icon,
    IconCompact,
    Segmented,
    Selection,
    Checkbox,
}

/// Product styling only. Focus/activation/disabled precedence remain widget-owned.
#[cfg(test)]
pub(crate) fn control(cx: &BuildCx, role: ControlRole) -> ControlStyle {
    control_with_tokens(
        cx,
        role,
        &ProductTokens::resolve(ResolvedAppearance::default()),
    )
}

pub(crate) fn control_with_tokens(
    cx: &BuildCx,
    role: ControlRole,
    tokens: &ProductTokens,
) -> ControlStyle {
    let mut style = if matches!(role, ControlRole::Icon | ControlRole::IconCompact) {
        cx.theme().icon_button.clone()
    } else {
        cx.theme().button.clone()
    };
    let opaque = tokens.appearance.opaque_surfaces();
    let is_hc = tokens.appearance.preset == ResolvedAppearancePreset::HighContrast;
    let is_light = tokens.appearance.preset == ResolvedAppearancePreset::Light;
    style.min_height = CONTROL_HEIGHT;
    style.horizontal_padding = 12.0;
    style.icon_size = ICON_MD;
    style.radius = INPUT_RADIUS;
    style.border_width = if is_hc {
        BORDER_HIGH_CONTRAST
    } else {
        BORDER_HAIRLINE
    };
    style.normal_backdrop = None;
    style.selected_backdrop = None;
    style.hovered_backdrop = None;
    style.pressed_backdrop = None;
    style.pressed_feedback = !tokens.appearance.reduced_motion;

    if matches!(role, ControlRole::Primary) {
        style.min_height = BUTTON_HEIGHT;
        style.horizontal_padding = BUTTON_HORIZONTAL_PADDING;
        style.radius = BUTTON_RADIUS;
        style.border_width = if is_hc {
            BORDER_HIGH_CONTRAST
        } else {
            BORDER_NONE
        };
        return style;
    }

    let neutral_tint = |alpha| {
        if is_light {
            rgba(0.02, 0.025, 0.04, alpha)
        } else {
            neutral_white(alpha)
        }
    };
    style.normal = colors(
        neutral_tint(if opaque { 0.08 } else { 0.045 }),
        tokens.foreground,
        tokens.border_subtle,
    );
    style.hovered = colors(
        neutral_tint(if opaque { 0.14 } else { 0.10 }),
        tokens.foreground,
        tokens.border_strong,
    );
    style.pressed = colors(
        neutral_tint(if opaque { 0.22 } else { 0.16 }),
        tokens.foreground,
        tokens.border_strong,
    );
    // Accent selection, focus and disabled colors are inherited, not repainted locally.
    match role {
        ControlRole::Primary => unreachable!(),
        ControlRole::Secondary => {
            // Flat neutral rounded-rect action button with subtle hairline inside glass overlays.
            style.min_height = BUTTON_HEIGHT;
            style.horizontal_padding = BUTTON_HORIZONTAL_PADDING;
            style.radius = BUTTON_RADIUS;
            style.border_width = if is_hc {
                BORDER_HIGH_CONTRAST
            } else {
                BORDER_HAIRLINE
            };
            style.normal = colors(
                if is_hc {
                    tokens.surface_elevated
                } else {
                    neutral_tint(0.08)
                },
                tokens.foreground,
                if opaque {
                    tokens.border_strong
                } else {
                    tokens.border_subtle
                },
            );
            style.hovered = colors(
                if is_hc {
                    rgb(0.08, 0.08, 0.08)
                } else {
                    neutral_tint(0.15)
                },
                tokens.foreground,
                tokens.border_strong,
            );
            style.pressed = colors(
                if is_hc {
                    rgb(0.14, 0.14, 0.14)
                } else {
                    neutral_tint(0.05)
                },
                tokens.foreground,
                tokens.border_strong,
            );
        }
        ControlRole::Danger => {
            style.min_height = BUTTON_HEIGHT;
            style.horizontal_padding = BUTTON_HORIZONTAL_PADDING;
            style.radius = BUTTON_RADIUS;
            style.border_width = if is_hc {
                BORDER_HIGH_CONTRAST
            } else if opaque {
                BORDER_HAIRLINE
            } else {
                BORDER_NONE
            };
            let border = if is_hc {
                tokens.border_strong
            } else if opaque {
                tokens.danger_pressed
            } else {
                Color::TRANSPARENT
            };
            style.normal = colors(tokens.danger, tokens.danger_foreground, border);
            style.hovered = colors(
                tokens.danger_hover,
                tokens.danger_foreground,
                if is_hc || opaque {
                    tokens.border_strong
                } else {
                    Color::TRANSPARENT
                },
            );
            style.pressed = colors(tokens.danger_pressed, tokens.danger_foreground, border);
        }
        ControlRole::Icon | ControlRole::IconCompact => {
            let compact = matches!(role, ControlRole::IconCompact);
            style.min_height = if compact { 28.0 } else { BUTTON_HEIGHT };
            style.icon_size = if compact { ICON_MD } else { ICON_LG };
            style.horizontal_padding = if compact { SPACE_1 } else { 7.0 };
            style.radius = if compact {
                RAIL_ROW_RADIUS
            } else {
                BUTTON_RADIUS
            };
            style.border_width = BORDER_NONE;
            style.normal = colors(Color::TRANSPARENT, tokens.icon_default, Color::TRANSPARENT);
            style.hovered = colors(
                neutral_tint(if opaque { 0.12 } else { 0.08 }),
                tokens.foreground,
                Color::TRANSPARENT,
            );
            style.pressed = colors(
                neutral_tint(if opaque { 0.20 } else { 0.14 }),
                Color {
                    a: tokens.foreground.a * 0.65,
                    ..tokens.foreground
                },
                Color::TRANSPARENT,
            );
            style.selected = colors(
                neutral_tint(if opaque { 0.16 } else { 0.12 }),
                tokens.foreground,
                Color::TRANSPARENT,
            );
            style.disabled = colors(Color::TRANSPARENT, tokens.icon_muted, Color::TRANSPARENT);
            style.focus_ring = tokens.focus_ring;
        }
        ControlRole::Segmented => {
            // Compact HUD/toggle cluster capsule — full-pill reserved strictly here.
            style.min_height = 28.0;
            style.horizontal_padding = SPACE_2;
            style.radius = full_pill_radius(28.0);
            style.border_width = if is_hc {
                BORDER_HIGH_CONTRAST
            } else {
                BORDER_HAIRLINE
            };
            style.normal = colors(Color::TRANSPARENT, tokens.secondary, Color::TRANSPARENT);
            style.hovered = colors(
                neutral_tint(if opaque { 0.12 } else { 0.08 }),
                tokens.foreground,
                Color::TRANSPARENT,
            );
            style.pressed = colors(
                neutral_tint(if opaque { 0.20 } else { 0.14 }),
                tokens.foreground,
                Color::TRANSPARENT,
            );
            style.selected = if is_hc {
                colors(
                    tokens.accent,
                    tokens.accent_foreground,
                    tokens.border_strong,
                )
            } else {
                colors(
                    Color {
                        a: 0.20,
                        ..tokens.accent
                    },
                    tokens.accent,
                    Color {
                        a: 0.36,
                        ..tokens.accent
                    },
                )
            };
            style.disabled = colors(Color::TRANSPARENT, tokens.muted, Color::TRANSPARENT);
            style.focus_ring = tokens.focus_ring;
        }
        ControlRole::Selection => {
            style.normal.background = Color::TRANSPARENT;
            style.normal.border = Color::TRANSPARENT;
            style.horizontal_padding = SPACE_2;
            style.border_width = if is_hc { BORDER_EMPHASIS } else { BORDER_NONE };
            style.hovered = colors(
                neutral_tint(if opaque { 0.12 } else { 0.06 }),
                tokens.foreground,
                if is_hc {
                    tokens.border_subtle
                } else {
                    Color::TRANSPARENT
                },
            );
            style.hovered_backdrop = style.selected_backdrop;
            style.pressed_feedback = false;
        }
        ControlRole::Quiet | ControlRole::Checkbox => {
            style.border_width = BORDER_NONE;
            style.normal.background = Color::TRANSPARENT;
            style.normal.foreground = tokens.secondary;
            style.disabled.background = Color::TRANSPARENT;
            if matches!(role, ControlRole::Checkbox) {
                // The checkmark conveys selection, not a second primary-button surface.
                style.min_height = 28.0;
                style.horizontal_padding = SPACE_1;
                style.normal.foreground = tokens.foreground;
                style.selected = style.normal;
            }
        }
    }
    style
}

#[allow(dead_code)] // Consumed by T0002–T0004 migrations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StatusSeverity {
    Neutral,
    Running,
    Success,
    Warning,
    Error,
}

impl StatusSeverity {
    fn palette(self, tokens: &ProductTokens) -> (Color, Color, Color) {
        let is_hc = tokens.appearance.preset == ResolvedAppearancePreset::HighContrast;
        let (fg, bg) = match self {
            Self::Neutral => (tokens.secondary, tokens.keycap_fill),
            Self::Running => (tokens.status_running, tokens.status_running_bg),
            Self::Success => (tokens.status_success, tokens.status_success_bg),
            Self::Warning => (tokens.warning, tokens.status_warning_bg),
            Self::Error => (tokens.status_error, tokens.status_error_bg),
        };
        let border = if is_hc { fg } else { Color { a: 0.28, ..fg } };
        (fg, bg, border)
    }
}

/// Shared keycap badge primitive (`4 dp` micro radius).
#[allow(dead_code)] // Consumed by T0003–T0004 migrations.
pub(crate) fn keycap_badge(label: impl Into<String>, tokens: &ProductTokens) -> View {
    let decoration = BoxDecoration::new()
        .try_color(tokens.keycap_fill)
        .expect("valid keycap fill")
        .border(Border::all(tokens.keycap_border, BORDER_HAIRLINE).expect("valid keycap border"))
        .border_radius(BorderRadius::all(KEYCAP_RADIUS).expect("valid keycap radius"));
    let label = TextLabel::new(label)
        .scale(TextRole::Keycap.scale())
        .unwrap()
        .foreground(TextRole::Keycap.foreground(tokens))
        .unwrap();
    harbor_widget::view! {
        DecoratedBox::new(decoration)
            => Padding::new(Insets::symmetric(SPACE_1, 2.0)).expect("valid keycap padding")
            => label;
    }
}

/// Shared compact status pill primitive (`RADIUS_PILL` reserved for HUD/status pills).
#[allow(dead_code)] // Consumed by T0002–T0004 migrations.
pub(crate) fn status_pill(
    label: impl Into<String>,
    severity: StatusSeverity,
    icon: Option<LucideIcon>,
    tokens: &ProductTokens,
) -> View {
    let (fg, bg, border_color) = severity.palette(tokens);
    let is_hc = tokens.appearance.preset == ResolvedAppearancePreset::HighContrast;
    let decoration = BoxDecoration::new()
        .try_color(bg)
        .expect("valid status pill fill")
        .border(
            Border::all(
                border_color,
                if is_hc {
                    BORDER_HIGH_CONTRAST
                } else {
                    BORDER_HAIRLINE
                },
            )
            .expect("valid status pill border"),
        )
        .border_radius(BorderRadius::all(full_pill_radius(20.0)).unwrap());
    let text_node = TextLabel::new(label)
        .scale(TextRole::MonoBadge.scale())
        .unwrap()
        .foreground(fg)
        .unwrap();
    harbor_widget::view! {
        DecoratedBox::new(decoration)
            => Padding::new(Insets::symmetric(SPACE_2, 2.0)).expect("valid status pill padding")
            => Row::new()
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .gap(ICON_LABEL_GAP_COMPACT) => {
                    if let Some(lucide) = icon {
                        Icon::new(lucide)
                            .size(ICON_XS)
                            .unwrap()
                            .foreground(fg)
                            .unwrap();
                    }
                    text_node;
                }
    }
}

/// Shared section header primitive using `TextRole::Section`.
#[allow(dead_code)] // Consumed by T0004 modal/popup migrations.
pub(crate) fn section_header(label: impl Into<String>, tokens: &ProductTokens) -> View {
    harbor_widget::view! {
        Padding::new(Insets::trbl(0.0, 0.0, SPACE_1, 0.0)).expect("valid section header padding")
            => text_with_tokens(label, TextRole::Section, tokens);
    }
}

/// Shared input container decoration (`8 dp` standard radius).
#[allow(dead_code)] // Consumed by T0003–T0004 migrations.
pub(crate) fn input_decoration(tokens: &ProductTokens) -> BoxDecoration {
    let mut decoration = BoxDecoration::new()
        .try_color(tokens.input_fill)
        .expect("valid input fill")
        .border_radius(BorderRadius::all(INPUT_RADIUS).expect("valid input radius"));
    if let Some(border) = tokens.input_border {
        decoration = decoration.border(border);
    }
    decoration
}

pub(crate) struct InteractiveRowStyleSpec {
    pub foreground: Color,
    pub min_height: f32,
    pub horizontal_padding: f32,
    pub hc_border_width: f32,
    pub hc_selected_border: bool,
}

pub(crate) fn interactive_row_style(
    cx: &BuildCx,
    tokens: &ProductTokens,
    spec: InteractiveRowStyleSpec,
) -> ControlStyle {
    let mut style = cx.theme().button.clone();
    let foreground = spec.foreground;
    let is_hc = tokens.appearance.preset == ResolvedAppearancePreset::HighContrast;
    let tint = |alpha: f32| Color {
        a: alpha,
        ..foreground
    };
    let colors = |alpha: f32, border: Color| ControlColors {
        background: if is_hc && alpha > 0.0 {
            Color {
                a: alpha,
                ..tokens.accent
            }
        } else {
            tint(alpha)
        },
        border,
        foreground,
    };
    style.min_height = spec.min_height;
    style.horizontal_padding = spec.horizontal_padding;
    style.border_width = if is_hc {
        spec.hc_border_width
    } else {
        BORDER_NONE
    };
    style.radius = RAIL_ROW_RADIUS;
    style.normal_backdrop = None;
    style.selected_backdrop = None;
    style.hovered_backdrop = None;
    style.pressed_backdrop = None;
    style.normal = colors(0.0, Color::TRANSPARENT);
    style.disabled = ControlColors {
        background: Color::TRANSPARENT,
        border: Color::TRANSPARENT,
        foreground: tokens.muted,
    };
    style.hovered = colors(
        tokens.rail_hover_alpha,
        if is_hc {
            tokens.border_subtle
        } else {
            Color::TRANSPARENT
        },
    );
    style.pressed = colors(
        tokens.rail_pressed_alpha,
        if is_hc {
            tokens.border_strong
        } else {
            Color::TRANSPARENT
        },
    );
    style.selected = colors(
        tokens.rail_selected_alpha,
        if is_hc && spec.hc_selected_border {
            tokens.border_strong
        } else {
            Color::TRANSPARENT
        },
    );
    style.focus_ring = tokens.focus_ring;
    style.pressed_feedback = !tokens.appearance.reduced_motion;
    style
}
