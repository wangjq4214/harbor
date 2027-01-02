use harbor_app::workspace::{ResolvedAppearance, ResolvedAppearancePreset};
use harbor_widget::{
    style::{Border, BorderRadius, BoxDecoration, Color, ControlStyle, Theme},
    theme::SplitDividerStyle,
};

use super::tokens::{
    BORDER_EMPHASIS, BORDER_HAIRLINE, BORDER_HIGH_CONTRAST, ProductTokens, RAIL_ROW_RADIUS, colors,
    neutral_white, rgb, rgba,
};

/// Computes the flat row fill color for floating overlays (palette rows, popup icon buttons).
pub(crate) fn overlay_row_fill(
    tokens: &ProductTokens,
    foreground: Color,
    state: harbor_widget::InteractionState,
) -> Option<Color> {
    if tokens.appearance.opaque_surfaces() {
        let is_hc = tokens.appearance.preset == ResolvedAppearancePreset::HighContrast;
        return if !state.disabled && state.pressed {
            Some(if is_hc {
                Color {
                    r: 0.08,
                    g: 0.38,
                    b: 0.78,
                    a: 1.0,
                }
            } else {
                Color {
                    a: 0.18,
                    ..tokens.accent
                }
            })
        } else if state.selected {
            Some(if is_hc {
                tokens.accent
            } else {
                Color {
                    a: if !state.disabled && state.hovered {
                        0.22
                    } else {
                        0.16
                    },
                    ..tokens.accent
                }
            })
        } else if !state.disabled && state.hovered {
            Some(if is_hc {
                Color {
                    r: 0.06,
                    g: 0.06,
                    b: 0.06,
                    a: 1.0,
                }
            } else {
                Color {
                    a: 0.10,
                    ..foreground
                }
            })
        } else {
            None
        };
    }

    let is_light = tokens.appearance.preset == ResolvedAppearancePreset::Light;
    let alpha = if !state.disabled && state.pressed {
        if is_light { 0.18 } else { 0.14 }
    } else if state.selected {
        if !state.disabled && state.hovered {
            if is_light { 0.15 } else { 0.12 }
        } else if is_light {
            0.12
        } else {
            0.10
        }
    } else if !state.disabled && state.hovered {
        if is_light { 0.09 } else { 0.06 }
    } else {
        return None;
    };
    let row_tint = if is_light && state.selected {
        tokens.accent
    } else {
        foreground
    };
    Some(Color {
        a: alpha,
        ..row_tint
    })
}

/// Builds the flat non-glass `BoxDecoration` for an overlay row (e.g., command palette suggestion).
/// Uses `RAIL_ROW_RADIUS` (`6 dp`) for category consistency with rail rows and concentric fit inside `12 dp` panels.
pub(crate) fn overlay_row_decoration(
    tokens: &ProductTokens,
    foreground: Color,
    state: harbor_widget::InteractionState,
) -> Option<BoxDecoration> {
    let fill = overlay_row_fill(tokens, foreground, state)?;
    let mut decoration = BoxDecoration::new()
        .try_color(fill)
        .expect("valid overlay row fill color")
        .border_radius(BorderRadius::all(RAIL_ROW_RADIUS).expect("valid overlay row radius"));
    if tokens.appearance.opaque_surfaces() {
        let is_hc = tokens.appearance.preset == ResolvedAppearancePreset::HighContrast;
        let border_color = if (!state.disabled && state.pressed) || state.selected {
            tokens.border_strong
        } else {
            tokens.border_subtle
        };
        decoration = decoration.border(
            Border::all(
                border_color,
                if is_hc {
                    BORDER_EMPHASIS
                } else {
                    BORDER_HAIRLINE
                },
            )
            .expect("valid overlay row border"),
        );
    }
    Some(decoration)
}

/// Resolves the widget `Theme` for the given application appearance state.
pub(crate) fn theme_for(inherited: &Theme, appearance: ResolvedAppearance) -> Theme {
    let tokens = ProductTokens::resolve(appearance);
    let opaque = appearance.opaque_surfaces();
    let mut theme = inherited.clone();

    if opaque {
        let is_hc = appearance.preset == ResolvedAppearancePreset::HighContrast;
        let is_light = appearance.preset == ResolvedAppearancePreset::Light;
        let normal_border = if is_hc {
            tokens.border_strong
        } else {
            tokens.border_subtle
        };
        let primary_fg = tokens.accent_foreground;
        theme.button.normal = colors(tokens.accent, primary_fg, normal_border);
        theme.button.hovered = colors(tokens.accent_hover, primary_fg, tokens.border_strong);
        theme.button.pressed = colors(tokens.accent_pressed, primary_fg, tokens.border_strong);
        theme.button.selected = colors(
            if is_light {
                rgba(tokens.accent.r, tokens.accent.g, tokens.accent.b, 0.18)
            } else {
                tokens.accent
            },
            if is_light {
                tokens.foreground
            } else {
                primary_fg
            },
            tokens.border_strong,
        );
        theme.button.normal_backdrop = None;
        theme.button.selected_backdrop = None;
        theme.button.hovered_backdrop = None;
        theme.button.pressed_backdrop = None;
        theme.button.disabled = colors(
            if is_light {
                rgb(0.78, 0.80, 0.84)
            } else if is_hc {
                rgb(0.03, 0.03, 0.03)
            } else {
                rgb(0.07, 0.075, 0.10)
            },
            tokens.muted,
            tokens.border_subtle,
        );
        theme.button.border_width = if is_hc {
            BORDER_HIGH_CONTRAST
        } else {
            BORDER_HAIRLINE
        };
        theme.button.focus_ring = tokens.focus_ring;
        theme.button.pressed_feedback = !appearance.reduced_motion;

        theme.icon_button = ControlStyle {
            normal: colors(Color::TRANSPARENT, tokens.foreground, Color::TRANSPARENT),
            hovered: colors(
                if is_hc {
                    rgb(0.08, 0.08, 0.08)
                } else if is_light {
                    rgba(0.02, 0.025, 0.04, 0.10)
                } else {
                    rgba(1.0, 1.0, 1.0, 0.12)
                },
                tokens.foreground,
                if is_hc {
                    tokens.border_strong
                } else {
                    Color::TRANSPARENT
                },
            ),
            pressed: colors(
                if is_hc {
                    rgb(0.14, 0.14, 0.14)
                } else if is_light {
                    rgba(0.02, 0.025, 0.04, 0.18)
                } else {
                    rgba(1.0, 1.0, 1.0, 0.20)
                },
                tokens.foreground,
                if is_hc {
                    tokens.border_strong
                } else {
                    Color::TRANSPARENT
                },
            ),
            selected: colors(
                if is_hc {
                    rgb(0.12, 0.12, 0.12)
                } else if is_light {
                    rgba(0.02, 0.025, 0.04, 0.14)
                } else {
                    rgba(1.0, 1.0, 1.0, 0.16)
                },
                tokens.foreground,
                tokens.border_subtle,
            ),
            disabled: colors(Color::TRANSPARENT, tokens.muted, Color::TRANSPARENT),
            normal_backdrop: None,
            selected_backdrop: None,
            hovered_backdrop: None,
            pressed_backdrop: None,
            focus_ring: tokens.focus_ring,
            pressed_feedback: !appearance.reduced_motion,
            ..theme.icon_button
        };
    } else {
        // Translucent Glacier glass recipe (Dark or Light); interior buttons remain flat
        // (no nested backdrop passes) inside outer Liquid Glass floating overlays.
        let tint = overlay_row_fill(
            &tokens,
            tokens.accent,
            harbor_widget::InteractionState {
                selected: true,
                ..Default::default()
            },
        )
        .expect("selected glass recipe");

        let is_light = appearance.preset == ResolvedAppearancePreset::Light;
        theme.button.normal = colors(
            Color {
                a: if is_light { 0.86 } else { 0.52 },
                ..tokens.accent
            },
            tokens.accent_foreground,
            Color::TRANSPARENT,
        );
        theme.button.hovered = colors(
            Color {
                a: if is_light { 0.94 } else { 0.66 },
                ..tokens.accent_hover
            },
            tokens.accent_foreground,
            Color::TRANSPARENT,
        );
        theme.button.pressed = colors(
            Color {
                a: if is_light { 0.78 } else { 0.44 },
                ..tokens.accent_pressed
            },
            tokens.accent_foreground,
            Color::TRANSPARENT,
        );
        theme.button.normal_backdrop = None;
        theme.button.selected = colors(
            tint,
            if is_light {
                tokens.foreground
            } else {
                tokens.accent_foreground
            },
            Color::TRANSPARENT,
        );
        theme.button.selected_backdrop = None;
        theme.button.hovered_backdrop = None;
        theme.button.pressed_backdrop = None;
        theme.button.disabled = colors(
            if is_light {
                rgba(0.02, 0.025, 0.04, 0.06)
            } else {
                neutral_white(0.04)
            },
            if !is_light && appearance.window_active {
                inherited.button.disabled.foreground
            } else {
                tokens.muted
            },
            Color::TRANSPARENT,
        );
        theme.button.focus_ring = tokens.focus_ring;
        theme.button.pressed_feedback = !appearance.reduced_motion;

        if is_light || !appearance.window_active || appearance.reduced_motion {
            theme.icon_button.normal =
                colors(Color::TRANSPARENT, tokens.foreground, Color::TRANSPARENT);
            theme.icon_button.hovered = colors(
                if is_light {
                    rgba(0.02, 0.025, 0.04, 0.08)
                } else {
                    neutral_white(0.08)
                },
                tokens.foreground,
                Color::TRANSPARENT,
            );
            theme.icon_button.pressed = colors(
                if is_light {
                    rgba(0.02, 0.025, 0.04, 0.14)
                } else {
                    neutral_white(0.14)
                },
                tokens.foreground,
                Color::TRANSPARENT,
            );
            theme.icon_button.selected = colors(
                if is_light {
                    rgba(0.02, 0.025, 0.04, 0.12)
                } else {
                    neutral_white(0.12)
                },
                tokens.foreground,
                Color::TRANSPARENT,
            );
            theme.icon_button.disabled =
                colors(Color::TRANSPARENT, tokens.muted, Color::TRANSPARENT);
            theme.icon_button.focus_ring = tokens.focus_ring;
            theme.icon_button.pressed_feedback = !appearance.reduced_motion;
        }
    }

    theme.divider = SplitDividerStyle {
        normal: tokens.divider_normal,
        hovered: tokens.divider_hovered,
        active: tokens.divider_active,
        thickness: if appearance.preset == ResolvedAppearancePreset::HighContrast {
            BORDER_HIGH_CONTRAST
        } else {
            BORDER_HAIRLINE
        },
    };
    theme.tooltip = crate::appearance::GlassAppearance::tooltip_for(appearance);
    theme.reduced_motion = appearance.reduced_motion;
    theme
}

/// Glacier-blue application recipe, injected through widget ThemeProvider.
/// Only the first consumer's subtree adopts it; generic/terminal themes stay unchanged.
#[cfg(test)]
pub(crate) fn theme(inherited: &Theme) -> Theme {
    theme_for(inherited, ResolvedAppearance::default())
}
