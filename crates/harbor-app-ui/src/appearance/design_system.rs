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
pub(crate) use theme::theme;
pub(crate) use theme::{overlay_row_decoration, overlay_row_fill, theme_for};
#[cfg(test)]
pub(crate) use tokens::{BUTTON_HEIGHT, BUTTON_HORIZONTAL_PADDING, BUTTON_PILL_RADIUS};
pub(crate) use tokens::{
    FIELD_GAP, INPUT_PADDING, INPUT_RADIUS, LABEL_GAP, PANEL_PADDING, PANEL_RADIUS, ProductTokens,
    RAIL_ROW_RADIUS, SECTION_GAP, TERMINAL_RADIUS, TOOLTIP_RADIUS,
};

#[cfg(test)]
mod tests;
