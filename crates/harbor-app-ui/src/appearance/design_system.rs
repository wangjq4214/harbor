//! Application visual roles; reusable widgets still own interaction and rendering.
//! Covers chrome, overlays, and dialogs. These are not widget defaults or terminal theme colors.

mod controls;
mod theme;
mod tokens;

#[cfg(test)]
pub(crate) use controls::control;
pub(crate) use controls::{
    ControlRole, InteractiveRowStyleSpec, TextRole, control_with_tokens, interactive_row_style,
    text_with_tokens,
};
#[cfg(test)]
pub(crate) use controls::{
    StatusSeverity, input_decoration, keycap_badge, numeric_readout_with_tokens, section_header,
    status_pill,
};
#[cfg(test)]
pub(crate) use theme::theme;
pub(crate) use theme::{overlay_row_decoration, overlay_row_fill, theme_for};
pub(crate) use tokens::{
    BADGE_RADIUS, BORDER_EMPHASIS, BORDER_HAIRLINE, BORDER_HIGH_CONTRAST, BUTTON_HEIGHT, FIELD_GAP,
    ICON_LABEL_GAP, ICON_LABEL_GAP_COMPACT, ICON_LG, ICON_MD, ICON_SM, ICON_XS, INPUT_PADDING,
    INPUT_RADIUS, LABEL_GAP, PANEL_PADDING, PANEL_RADIUS, ProductTokens, RADIUS_PILL,
    RAIL_ROW_RADIUS, SECTION_GAP, SPACE_1, SPACE_2, SPACE_3, TERMINAL_RADIUS, TOOLTIP_RADIUS,
    concentric_radius, full_pill_radius, with_alpha,
};
#[cfg(test)]
pub(crate) use tokens::{
    BORDER_NONE, BUTTON_HORIZONTAL_PADDING, BUTTON_RADIUS, ICON_STROKE_DEFAULT, KEYCAP_RADIUS,
    RADIUS_LG, RADIUS_MD, RADIUS_SM, RADIUS_XS, SPACE_4, SPACE_6, SPACE_8, SPACE_12,
};

#[cfg(test)]
mod anti_drift;
#[cfg(test)]
mod tests;
