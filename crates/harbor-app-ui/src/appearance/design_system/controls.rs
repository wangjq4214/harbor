#[cfg(test)]
use harbor_app::workspace::ResolvedAppearance;
use harbor_app::workspace::ResolvedAppearancePreset;
use harbor_widget::{
    prelude::{BuildCx, TextLabel},
    style::{Color, ControlColors, ControlStyle},
};

use super::tokens::{
    BUTTON_HEIGHT, BUTTON_HORIZONTAL_PADDING, BUTTON_PILL_RADIUS, CONTROL_HEIGHT, INPUT_RADIUS,
    ProductTokens, RAIL_ROW_RADIUS, colors, neutral_white, rgb, rgba,
};

#[derive(Clone, Copy)]
pub(crate) enum TextRole {
    Title,
    Section,
    Label,
    Supporting,
    Warning,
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
    let (scale, color) = match role {
        TextRole::Title => (1.6, tokens.foreground),
        TextRole::Section => (1.2, tokens.foreground),
        TextRole::Label => (0.95, tokens.foreground),
        TextRole::Supporting => (0.9, tokens.secondary),
        TextRole::Warning => (0.9, tokens.warning),
    };
    TextLabel::new(value)
        .wrap()
        .scale(scale)
        .unwrap()
        .foreground(color)
        .unwrap()
}

#[derive(Clone, Copy)]
pub(crate) enum ControlRole {
    Primary,
    Secondary,
    Quiet,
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
    let mut style = cx.theme().button.clone();
    let opaque = tokens.appearance.opaque_surfaces();
    let is_hc = tokens.appearance.preset == ResolvedAppearancePreset::HighContrast;
    let is_light = tokens.appearance.preset == ResolvedAppearancePreset::Light;
    style.min_height = CONTROL_HEIGHT;
    style.horizontal_padding = 12.0;
    style.icon_size = 16.0;
    style.radius = INPUT_RADIUS;
    style.border_width = if is_hc { 2.0 } else { 1.0 };
    style.normal_backdrop = None;
    style.selected_backdrop = None;
    style.hovered_backdrop = None;
    style.pressed_backdrop = None;
    if matches!(role, ControlRole::Primary) {
        style.min_height = BUTTON_HEIGHT;
        style.horizontal_padding = BUTTON_HORIZONTAL_PADDING;
        style.radius = BUTTON_PILL_RADIUS;
        style.border_width = if is_hc { 2.0 } else { 0.0 };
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
            // Flat neutral pill with subtle hairline inside floating glass overlays.
            style.min_height = BUTTON_HEIGHT;
            style.horizontal_padding = BUTTON_HORIZONTAL_PADDING;
            style.radius = BUTTON_PILL_RADIUS;
            style.border_width = if is_hc { 2.0 } else { 1.0 };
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
        ControlRole::Selection => {
            style.normal.background = Color::TRANSPARENT;
            style.normal.border = Color::TRANSPARENT;
            style.horizontal_padding = 8.0;
            style.border_width = if is_hc { 1.5 } else { 0.0 };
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
            style.border_width = 0.0;
            style.normal.background = Color::TRANSPARENT;
            style.normal.foreground = tokens.secondary;
            style.disabled.background = Color::TRANSPARENT;
            if matches!(role, ControlRole::Checkbox) {
                // The checkmark conveys selection, not a second primary-button surface.
                style.min_height = 28.0;
                style.horizontal_padding = 4.0;
                style.normal.foreground = tokens.foreground;
                style.selected = style.normal;
            }
        }
    }
    style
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
    style.border_width = if is_hc { spec.hc_border_width } else { 0.0 };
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
