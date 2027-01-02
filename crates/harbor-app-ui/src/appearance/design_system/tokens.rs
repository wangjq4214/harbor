use harbor_app::workspace::{ResolvedAppearance, ResolvedAppearancePreset};
use harbor_widget::style::{Border, Color, ControlColors};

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

pub(super) const fn neutral_white(a: f32) -> Color {
    Color { a, ..Color::WHITE }
}

pub(super) const fn rgb(r: f32, g: f32, b: f32) -> Color {
    Color { r, g, b, a: 1.0 }
}

pub(super) const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
    Color { r, g, b, a }
}

pub(super) const fn colors(background: Color, foreground: Color, border: Color) -> ControlColors {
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

    pub fn tab_color_tag(&self, tag: harbor_app::tab_model::TabColorTag) -> Color {
        use harbor_app::tab_model::TabColorTag;
        match (self.appearance.preset, tag) {
            (ResolvedAppearancePreset::Dark, TabColorTag::Red) => rgb(0.95, 0.36, 0.38),
            (ResolvedAppearancePreset::Dark, TabColorTag::Orange) => rgb(0.96, 0.58, 0.25),
            (ResolvedAppearancePreset::Dark, TabColorTag::Yellow) => rgb(0.95, 0.80, 0.26),
            (ResolvedAppearancePreset::Dark, TabColorTag::Green) => rgb(0.32, 0.82, 0.50),
            (ResolvedAppearancePreset::Dark, TabColorTag::Cyan) => rgb(0.24, 0.78, 0.88),
            (ResolvedAppearancePreset::Dark, TabColorTag::Blue) => rgb(0.34, 0.60, 0.98),
            (ResolvedAppearancePreset::Dark, TabColorTag::Purple) => rgb(0.72, 0.50, 0.98),
            (ResolvedAppearancePreset::Light, TabColorTag::Red) => rgb(0.78, 0.14, 0.18),
            (ResolvedAppearancePreset::Light, TabColorTag::Orange) => rgb(0.80, 0.36, 0.04),
            (ResolvedAppearancePreset::Light, TabColorTag::Yellow) => rgb(0.68, 0.50, 0.02),
            (ResolvedAppearancePreset::Light, TabColorTag::Green) => rgb(0.10, 0.52, 0.24),
            (ResolvedAppearancePreset::Light, TabColorTag::Cyan) => rgb(0.04, 0.48, 0.58),
            (ResolvedAppearancePreset::Light, TabColorTag::Blue) => rgb(0.10, 0.36, 0.82),
            (ResolvedAppearancePreset::Light, TabColorTag::Purple) => rgb(0.46, 0.22, 0.76),
            (ResolvedAppearancePreset::HighContrast, TabColorTag::Red) => rgb(1.0, 0.34, 0.34),
            (ResolvedAppearancePreset::HighContrast, TabColorTag::Orange) => rgb(1.0, 0.66, 0.16),
            (ResolvedAppearancePreset::HighContrast, TabColorTag::Yellow) => rgb(1.0, 0.90, 0.18),
            (ResolvedAppearancePreset::HighContrast, TabColorTag::Green) => rgb(0.26, 0.96, 0.42),
            (ResolvedAppearancePreset::HighContrast, TabColorTag::Cyan) => rgb(0.20, 0.92, 1.0),
            (ResolvedAppearancePreset::HighContrast, TabColorTag::Blue) => rgb(0.38, 0.68, 1.0),
            (ResolvedAppearancePreset::HighContrast, TabColorTag::Purple) => rgb(0.82, 0.56, 1.0),
        }
    }
}
