//! Application visual roles; reusable widgets still own interaction and rendering.
//! Covers chrome, overlays, and dialogs. These are not widget defaults or terminal theme colors.
use harbor_app::workspace::{ResolvedAppearance, ResolvedAppearancePreset};
use harbor_widget::{
    prelude::{BuildCx, TextLabel},
    style::{Border, BorderRadius, BoxDecoration, Color, ControlColors, ControlStyle, Theme},
    theme::SplitDividerStyle,
};

pub(crate) const SECTION_GAP: f32 = 24.0;
pub(crate) const FIELD_GAP: f32 = 12.0;
pub(crate) const LABEL_GAP: f32 = 6.0;
pub(crate) const PANEL_PADDING: f32 = 24.0;
pub(crate) const INPUT_PADDING: f32 = 8.0;
pub(crate) const CONTROL_HEIGHT: f32 = 36.0;
pub(crate) const BUTTON_HEIGHT: f32 = 32.0;
pub(crate) const BUTTON_PILL_RADIUS: f32 = BUTTON_HEIGHT / 2.0;
pub(crate) const BUTTON_HORIZONTAL_PADDING: f32 = 16.0;
pub(crate) const PANEL_RADIUS: f32 = 12.0;
pub(crate) const INPUT_RADIUS: f32 = 7.0;
pub(crate) const TOOLTIP_RADIUS: f32 = 6.0;
pub(crate) const RAIL_ROW_RADIUS: f32 = 6.0;
pub(crate) const TERMINAL_RADIUS: f32 = 8.0;
#[cfg(test)]
#[allow(dead_code)]
pub(crate) const DIVIDER: Color = neutral_white(0.12);
#[cfg(test)]
#[allow(dead_code)]
pub(crate) const FOREGROUND: Color = neutral_white(0.96);
#[cfg(test)]
#[allow(dead_code)]
pub(crate) const SECONDARY: Color = neutral_white(0.72);
pub(crate) const WARNING: Color = Color {
    r: 1.0,
    g: 0.76,
    b: 0.53,
    a: 1.0,
};

const fn neutral_white(a: f32) -> Color {
    Color { a, ..Color::WHITE }
}

const fn rgb(r: f32, g: f32, b: f32) -> Color {
    Color { r, g, b, a: 1.0 }
}

const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
    Color { r, g, b, a }
}

const fn colors(background: Color, foreground: Color, border: Color) -> ControlColors {
    ControlColors {
        background,
        foreground,
        border,
    }
}

/// Unified semantic product design tokens resolved for a given application appearance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ProductTokens {
    pub appearance: ResolvedAppearance,
    pub foreground: Color,
    pub secondary: Color,
    pub muted: Color,
    pub warning: Color,
    pub divider: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub accent_pressed: Color,
    pub focus_ring: Color,
    pub border_subtle: Color,
    pub border_strong: Color,
    pub border_width: f32,
    pub surface_opaque_base: Color,
    pub surface_elevated: Color,
    pub input_fill: Color,
    pub input_border: Option<Border>,
    pub keycap_fill: Color,
    pub keycap_border: Color,
    pub preview_row_alt: Color,
    pub preview_gutter: Color,
    pub terminal_shadow: Color,
    pub rail_hover_alpha: f32,
    pub rail_selected_alpha: f32,
    pub rail_pressed_alpha: f32,
    pub divider_normal: Color,
    pub divider_hovered: Color,
    pub divider_active: Color,
    pub match_highlight_fg: Color,
    pub match_highlight_bg: Color,
    pub status_running: Color,
    pub status_success: Color,
    pub status_error: Color,
    pub window_backdrop_fallback: [f32; 3],
}

impl ProductTokens {
    pub fn resolve(appearance: ResolvedAppearance) -> Self {
        let opaque = appearance.opaque_surfaces();
        let inactive_dim = if appearance.window_active { 1.0 } else { 0.72 };
        let inactive_border = if appearance.window_active { 1.0 } else { 0.65 };

        match appearance.preset {
            ResolvedAppearancePreset::Dark => {
                let foreground = rgba(1.0, 1.0, 1.0, 1.0 * inactive_dim);
                let secondary = rgba(1.0, 1.0, 1.0, 0.72 * inactive_dim);
                let muted = rgba(1.0, 1.0, 1.0, 0.50 * inactive_dim);
                let border_subtle = rgba(1.0, 1.0, 1.0, 0.14 * inactive_border);
                let border_strong = rgba(1.0, 1.0, 1.0, 0.24 * inactive_border);
                let surface_opaque_base = if appearance.window_active {
                    rgb(0.032, 0.035, 0.055)
                } else {
                    rgb(0.045, 0.048, 0.068)
                };
                let surface_elevated = if appearance.window_active {
                    rgb(0.048, 0.052, 0.080)
                } else {
                    rgb(0.058, 0.062, 0.090)
                };
                let input_fill = if opaque {
                    rgb(0.024, 0.027, 0.042)
                } else {
                    rgba(0.0, 0.0, 0.0, 0.24)
                };
                Self {
                    appearance,
                    foreground,
                    secondary,
                    muted,
                    warning: WARNING,
                    divider: rgba(1.0, 1.0, 1.0, 0.12 * inactive_border),
                    accent: rgb(0.08, 0.55, 1.0),
                    accent_hover: rgb(0.16, 0.64, 1.0),
                    accent_pressed: rgb(0.04, 0.42, 0.90),
                    focus_ring: rgba(1.0, 1.0, 1.0, if opaque { 0.75 } else { 0.42 }),
                    border_subtle,
                    border_strong,
                    border_width: if opaque { 1.0 } else { 0.0 },
                    surface_opaque_base,
                    surface_elevated,
                    input_fill,
                    input_border: Some(
                        Border::all(
                            rgba(
                                1.0,
                                1.0,
                                1.0,
                                (if opaque { 0.28 } else { 0.18 }) * inactive_border,
                            ),
                            1.0,
                        )
                        .expect("valid input border"),
                    ),
                    keycap_fill: rgba(1.0, 1.0, 1.0, 0.06),
                    keycap_border: rgba(1.0, 1.0, 1.0, 0.25 * inactive_border),
                    preview_row_alt: rgba(1.0, 1.0, 1.0, 0.04),
                    preview_gutter: rgba(1.0, 1.0, 1.0, 0.42 * inactive_dim),
                    terminal_shadow: rgba(0.0, 0.0, 0.0, 0.10),
                    rail_hover_alpha: 0.06,
                    rail_selected_alpha: 0.10,
                    rail_pressed_alpha: 0.12,
                    divider_normal: rgba(1.0, 1.0, 1.0, 0.12 * inactive_border),
                    divider_hovered: rgba(1.0, 1.0, 1.0, 0.34),
                    divider_active: rgba(0.08, 0.55, 1.0, 0.85),
                    match_highlight_fg: rgba(0.38, 0.78, 1.0, 1.0 * inactive_dim),
                    match_highlight_bg: rgba(0.08, 0.55, 1.0, 0.22 * inactive_dim),
                    status_running: rgb(0.45, 0.78, 1.0),
                    status_success: rgb(0.46, 0.86, 0.62),
                    status_error: rgb(1.0, 0.44, 0.44),
                    window_backdrop_fallback: [0.1176, 0.1176, 0.1176],
                }
            }
            ResolvedAppearancePreset::Light => {
                // Linear-light values tuned for legible dark-on-light day chrome.
                let ink_alpha = if appearance.window_active { 0.92 } else { 0.68 };
                let foreground = rgba(0.015, 0.018, 0.025, ink_alpha);
                let secondary = rgba(0.025, 0.032, 0.045, 0.76 * inactive_dim);
                let muted = rgba(0.04, 0.05, 0.07, 0.56 * inactive_dim);
                let border_subtle = rgba(0.02, 0.025, 0.04, 0.16 * inactive_border);
                let border_strong = rgba(0.02, 0.025, 0.04, 0.30 * inactive_border);
                let surface_opaque_base = if appearance.window_active {
                    rgb(0.84, 0.86, 0.90)
                } else {
                    rgb(0.76, 0.79, 0.83)
                };
                let surface_elevated = if appearance.window_active {
                    rgb(0.90, 0.92, 0.95)
                } else {
                    rgb(0.82, 0.84, 0.88)
                };
                let input_fill = if opaque {
                    rgb(0.96, 0.97, 0.98)
                } else {
                    rgba(1.0, 1.0, 1.0, 0.36)
                };
                Self {
                    appearance,
                    foreground,
                    secondary,
                    muted,
                    warning: rgb(0.62, 0.24, 0.01),
                    divider: rgba(0.02, 0.025, 0.04, 0.16 * inactive_border),
                    accent: rgb(0.01, 0.26, 0.78),
                    accent_hover: rgb(0.02, 0.34, 0.88),
                    accent_pressed: rgb(0.01, 0.18, 0.62),
                    focus_ring: rgba(0.01, 0.26, 0.78, if opaque { 0.88 } else { 0.68 }),
                    border_subtle,
                    border_strong,
                    border_width: 1.0,
                    surface_opaque_base,
                    surface_elevated,
                    input_fill,
                    input_border: Some(
                        Border::all(
                            rgba(0.02, 0.025, 0.04, if opaque { 0.32 } else { 0.22 }),
                            1.0,
                        )
                        .expect("valid input border"),
                    ),
                    keycap_fill: rgba(0.02, 0.025, 0.04, 0.07),
                    keycap_border: rgba(0.02, 0.025, 0.04, 0.26 * inactive_border),
                    preview_row_alt: rgba(0.02, 0.025, 0.04, 0.05),
                    preview_gutter: rgba(0.02, 0.025, 0.04, 0.50 * inactive_dim),
                    terminal_shadow: rgba(0.0, 0.0, 0.0, 0.14),
                    rail_hover_alpha: 0.08,
                    rail_selected_alpha: 0.14,
                    rail_pressed_alpha: 0.18,
                    divider_normal: rgba(0.02, 0.025, 0.04, 0.18 * inactive_border),
                    divider_hovered: rgba(0.02, 0.025, 0.04, 0.44),
                    divider_active: rgba(0.01, 0.26, 0.78, 0.90),
                    match_highlight_fg: rgba(0.01, 0.26, 0.78, ink_alpha),
                    match_highlight_bg: rgba(0.01, 0.26, 0.78, 0.14 * inactive_dim),
                    status_running: rgb(0.02, 0.28, 0.76),
                    status_success: rgb(0.02, 0.38, 0.14),
                    status_error: rgb(0.68, 0.05, 0.05),
                    window_backdrop_fallback: [0.941, 0.949, 0.961],
                }
            }
            ResolvedAppearancePreset::HighContrast => {
                // Opaque high-contrast surface and crisp borders/focus rings.
                let foreground = if appearance.window_active {
                    Color::WHITE
                } else {
                    rgba(0.84, 0.84, 0.84, 1.0)
                };
                let secondary = if appearance.window_active {
                    rgb(0.82, 0.82, 0.82)
                } else {
                    rgb(0.66, 0.66, 0.66)
                };
                let border_subtle = if appearance.window_active {
                    rgb(0.72, 0.72, 0.72)
                } else {
                    rgb(0.42, 0.42, 0.42)
                };
                let border_strong = if appearance.window_active {
                    Color::WHITE
                } else {
                    rgb(0.56, 0.56, 0.56)
                };
                let accent = rgb(0.04, 0.44, 0.92);
                Self {
                    appearance,
                    foreground,
                    secondary,
                    muted: secondary,
                    warning: rgb(1.0, 0.82, 0.10),
                    divider: border_subtle,
                    accent,
                    accent_hover: rgb(0.10, 0.54, 1.0),
                    accent_pressed: rgb(0.02, 0.32, 0.76),
                    focus_ring: rgb(1.0, 0.86, 0.12),
                    border_subtle,
                    border_strong,
                    border_width: 2.0,
                    surface_opaque_base: Color::BLACK,
                    surface_elevated: rgb(0.015, 0.015, 0.02),
                    input_fill: Color::BLACK,
                    input_border: Some(
                        Border::all(border_strong, 1.5).expect("valid high contrast border"),
                    ),
                    keycap_fill: rgb(0.04, 0.04, 0.04),
                    keycap_border: border_strong,
                    preview_row_alt: rgb(0.025, 0.025, 0.025),
                    preview_gutter: secondary,
                    terminal_shadow: Color::TRANSPARENT,
                    rail_hover_alpha: 0.22,
                    rail_selected_alpha: 0.32,
                    rail_pressed_alpha: 0.40,
                    divider_normal: border_subtle,
                    divider_hovered: Color::WHITE,
                    divider_active: rgb(1.0, 0.86, 0.12),
                    match_highlight_fg: rgb(1.0, 0.86, 0.12),
                    match_highlight_bg: rgba(1.0, 0.86, 0.12, 0.22),
                    status_running: rgb(0.24, 0.78, 1.0),
                    status_success: rgb(0.20, 0.92, 0.36),
                    status_error: rgb(1.0, 0.28, 0.28),
                    window_backdrop_fallback: [0.0, 0.0, 0.0],
                }
            }
        }
    }
}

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
pub(crate) fn overlay_row_decoration(
    tokens: &ProductTokens,
    foreground: Color,
    state: harbor_widget::InteractionState,
) -> Option<BoxDecoration> {
    let fill = overlay_row_fill(tokens, foreground, state)?;
    let mut decoration = BoxDecoration::new()
        .try_color(fill)
        .expect("valid overlay row fill color")
        .border_radius(BorderRadius::all(PANEL_RADIUS).expect("valid overlay row radius"));
    if tokens.appearance.opaque_surfaces() {
        let is_hc = tokens.appearance.preset == ResolvedAppearancePreset::HighContrast;
        let border_color = if (!state.disabled && state.pressed) || state.selected {
            tokens.border_strong
        } else {
            tokens.border_subtle
        };
        decoration = decoration.border(
            Border::all(border_color, if is_hc { 1.5 } else { 1.0 })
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
        let primary_fg = Color::WHITE;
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
        theme.button.border_width = if is_hc { 2.0 } else { 1.0 };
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
            Color::WHITE,
            Color::TRANSPARENT,
        );
        theme.button.hovered = colors(
            Color {
                a: if is_light { 0.94 } else { 0.66 },
                ..tokens.accent_hover
            },
            Color::WHITE,
            Color::TRANSPARENT,
        );
        theme.button.pressed = colors(
            Color {
                a: if is_light { 0.78 } else { 0.44 },
                ..tokens.accent_pressed
            },
            Color::WHITE,
            Color::TRANSPARENT,
        );
        theme.button.normal_backdrop = None;
        theme.button.selected = colors(
            tint,
            if is_light {
                tokens.foreground
            } else {
                Color::WHITE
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
            2.0
        } else {
            1.0
        },
    };
    theme.tooltip = super::GlassAppearance::tooltip_for(appearance);
    theme.reduced_motion = appearance.reduced_motion;
    theme
}

/// Glacier-blue application recipe, injected through widget ThemeProvider.
/// Only the first consumer's subtree adopts it; generic/terminal themes stay unchanged.
#[cfg(test)]
pub(crate) fn theme(inherited: &Theme) -> Theme {
    theme_for(inherited, ResolvedAppearance::default())
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use harbor_widget::{
        Button, Component, Theme, ThemeProvider, runtime::Runtime, signal::Signal,
    };
    use std::{cell::RefCell, rc::Rc, time::Instant};

    #[test]
    fn control_accents_follow_the_injected_widget_theme() {
        let theme = Signal::new(Theme::default());
        let observed = Rc::new(RefCell::new(Vec::new()));
        let capture = observed.clone();
        let mut runtime = Runtime::new();
        runtime.set_root(ThemeProvider::from_signal(theme.clone()).child(
            move |cx: &mut BuildCx| {
                let styles: Vec<_> = [
                    ControlRole::Primary,
                    ControlRole::Secondary,
                    ControlRole::Selection,
                    ControlRole::Quiet,
                    ControlRole::Checkbox,
                ]
                .into_iter()
                .map(|role| control(cx, role))
                .collect();
                let button = Button::text("Theme probe")
                    .style(styles[0].clone())
                    .unwrap();
                capture.replace(styles);
                button.build(cx)
            },
        ));
        for color in [Color::RED, Color::GREEN] {
            let mut injected = Theme::default();
            injected.button.normal.background = color;
            injected.button.hovered.background = Color { a: 0.9, ..color };
            injected.button.pressed.background = Color { a: 0.8, ..color };
            injected.button.selected.background = Color { a: 0.4, ..color };
            injected.button.selected.border = color;
            injected.button.focus_ring = color;
            injected.button.selected_backdrop = None;
            theme.set(injected.clone());
            runtime.update(Instant::now());
            let styles = observed.borrow();
            assert_eq!(styles[0].normal, injected.button.normal);
            assert_eq!(styles[0].hovered, injected.button.hovered);
            assert_eq!(styles[0].pressed, injected.button.pressed);
            assert_eq!(styles[2].selected, injected.button.selected);
            assert!(styles.iter().all(|style| {
                style.normal_backdrop.is_none()
                    && style.selected_backdrop.is_none()
                    && style.hovered_backdrop.is_none()
                    && style.pressed_backdrop.is_none()
            }));
            assert!(styles.iter().all(|style| style.focus_ring == color));
        }
    }

    #[test]
    fn glacier_theme_preserves_other_roles_and_uses_flat_interior_pill_buttons() {
        let inherited = Theme::default();
        let themed = theme(&inherited);
        themed.validate().unwrap();
        assert_eq!(inherited, Theme::default());
        assert_eq!(themed.icon_button, inherited.icon_button);
        assert_eq!(themed.spacing, inherited.spacing);
        // Primary button uses translucent glacier-blue pill without nested backdrop glass.
        assert!((0.0..1.0).contains(&themed.button.normal.background.a));
        assert!(themed.button.normal.background.a > 0.0);
        assert_eq!(themed.button.normal.border, Color::TRANSPARENT);
        assert!(themed.button.normal_backdrop.is_none());
        // Focus ring is a softened neutral glass rim (no blue tint on neutral buttons).
        assert_eq!(themed.button.focus_ring.r, themed.button.focus_ring.g);
        assert_eq!(themed.button.focus_ring.g, themed.button.focus_ring.b);
        assert!(themed.button.focus_ring.a > 0.0 && themed.button.focus_ring.a < 1.0);
        let selection = themed.button.selected;
        assert!(selection.background.b > selection.background.g);
        assert!(selection.background.g > selection.background.r);
        assert!((0.0..1.0).contains(&selection.background.a));
        assert!(selection.background.a > 0.0);
        assert_eq!(selection.border, Color::TRANSPARENT);
        assert!(themed.button.selected_backdrop.is_none());
        assert!(themed.button.hovered_backdrop.is_none());
        assert!(themed.button.pressed_backdrop.is_none());
        assert_eq!(selection.foreground, Color::WHITE);

        let observed = Rc::new(RefCell::new(Vec::new()));
        let capture = observed.clone();
        let mut runtime = Runtime::new();
        runtime.set_root(
            ThemeProvider::new(themed)
                .unwrap()
                .child(move |cx: &mut BuildCx| {
                    let styles: Vec<_> = [
                        ControlRole::Primary,
                        ControlRole::Secondary,
                        ControlRole::Selection,
                        ControlRole::Quiet,
                        ControlRole::Checkbox,
                    ]
                    .into_iter()
                    .map(|role| control(cx, role))
                    .collect();
                    capture.replace(styles);
                    Button::text("Probe").build(cx)
                }),
        );
        runtime.update(Instant::now());
        let styles = observed.borrow();
        // Primary is borderless and Secondary carries a subtle 1dp hairline inside glass dialogs.
        assert_eq!(styles[0].min_height, BUTTON_HEIGHT);
        assert_eq!(styles[0].radius, BUTTON_PILL_RADIUS);
        assert_eq!(styles[0].horizontal_padding, BUTTON_HORIZONTAL_PADDING);
        assert_eq!(styles[0].border_width, 0.0);

        assert_eq!(styles[1].min_height, BUTTON_HEIGHT);
        assert_eq!(styles[1].radius, BUTTON_PILL_RADIUS);
        assert_eq!(styles[1].horizontal_padding, BUTTON_HORIZONTAL_PADDING);
        assert_eq!(styles[1].border_width, 1.0);
        assert!(styles[1].normal.border.a > 0.0);

        // No interior control role acquires nested backdrop glass.
        for style in styles.iter() {
            assert!(style.normal_backdrop.is_none());
            assert!(style.selected_backdrop.is_none());
            assert!(style.hovered_backdrop.is_none());
            assert!(style.pressed_backdrop.is_none());
        }
    }

    #[test]
    fn product_tokens_and_theme_cover_all_presets_fallbacks_and_window_states() {
        let dark = ProductTokens::resolve(ResolvedAppearance::default());
        let light = ProductTokens::resolve(ResolvedAppearance {
            preset: ResolvedAppearancePreset::Light,
            ..Default::default()
        });
        let hc = ProductTokens::resolve(ResolvedAppearance {
            preset: ResolvedAppearancePreset::HighContrast,
            ..Default::default()
        });
        let reduced_tp_dark = ProductTokens::resolve(ResolvedAppearance {
            preset: ResolvedAppearancePreset::Dark,
            reduced_transparency: true,
            ..Default::default()
        });
        let inactive_dark = ProductTokens::resolve(ResolvedAppearance {
            preset: ResolvedAppearancePreset::Dark,
            window_active: false,
            ..Default::default()
        });

        assert!(dark.foreground.r > 0.9 && light.foreground.r < 0.1);
        assert_eq!(hc.surface_opaque_base, Color::BLACK);
        assert_eq!(hc.foreground, Color::WHITE);
        assert!(hc.border_width >= 2.0);
        assert!(inactive_dark.foreground.a < dark.foreground.a);
        assert!(inactive_dark.divider.a < dark.divider.a);
        assert!(reduced_tp_dark.input_fill.a == 1.0);

        let inherited = Theme::default();
        let hc_theme = theme_for(
            &inherited,
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::HighContrast,
                ..Default::default()
            },
        );
        assert!(hc_theme.button.normal_backdrop.is_none());
        assert!(hc_theme.button.selected_backdrop.is_none());
        assert!(hc_theme.divider.normal.a > 0.0);
        assert!(hc_theme.divider.thickness >= 2.0);

        let rm_theme = theme_for(
            &inherited,
            ResolvedAppearance {
                reduced_motion: true,
                ..Default::default()
            },
        );
        assert!(rm_theme.reduced_motion);
        assert!(!rm_theme.button.pressed_feedback);
        assert!(!rm_theme.icon_button.pressed_feedback);
    }

    #[test]
    fn tooltip_theme_recipes_cover_glass_and_opaque_fallbacks() {
        let inherited = Theme::default();
        for preset in [
            ResolvedAppearancePreset::Dark,
            ResolvedAppearancePreset::Light,
        ] {
            let themed = theme_for(
                &inherited,
                ResolvedAppearance {
                    preset,
                    ..Default::default()
                },
            );
            themed.validate().unwrap();
            assert_eq!(themed.tooltip.radius, TOOLTIP_RADIUS);
            assert_eq!(
                themed.tooltip.backdrop,
                Some(harbor_widget::ControlBackdrop::glass(
                    harbor_widget::GlassStyle::regular()
                        .dark(preset != ResolvedAppearancePreset::Light)
                ))
            );
            assert!(themed.tooltip.shadow.is_none());
            assert_eq!(
                themed.tooltip.background,
                harbor_widget::Paint::Solid(Color::TRANSPARENT)
            );
        }

        for appearance in [
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::Dark,
                reduced_transparency: true,
                ..Default::default()
            },
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::Light,
                reduced_transparency: true,
                ..Default::default()
            },
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::HighContrast,
                ..Default::default()
            },
        ] {
            let themed = theme_for(&inherited, appearance);
            themed.validate().unwrap();
            assert_eq!(themed.tooltip.radius, TOOLTIP_RADIUS);
            assert!(themed.tooltip.backdrop.is_none());
            assert!(matches!(
                themed.tooltip.background,
                harbor_widget::Paint::Solid(color) if color.a == 1.0
            ));
            if appearance.preset == ResolvedAppearancePreset::HighContrast {
                assert!(themed.tooltip.border.width() >= 2.0);
                assert!(themed.tooltip.shadow.is_none());
            }
        }
    }
}
