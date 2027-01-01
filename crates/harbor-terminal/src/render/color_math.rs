//! Shared sRGB / WCAG luminance and contrast helpers for terminal render overlays.

use harbor_config::Palette;

pub(super) fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub(super) fn relative_luminance(rgba: [f32; 4]) -> f32 {
    0.2126 * srgb_to_linear(rgba[0])
        + 0.7152 * srgb_to_linear(rgba[1])
        + 0.0722 * srgb_to_linear(rgba[2])
}

pub(super) fn contrast_ratio(l1: f32, l2: f32) -> f32 {
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// Computes high-contrast foreground ink for text drawn on top of `fill`.
/// Prefers `palette.background`, then `palette.foreground`, falling back to
/// dark charcoal or pure white.
pub(super) fn contrast_ink_for_fill(fill: [f32; 4], palette: &Palette) -> [f32; 4] {
    let fill_lum = relative_luminance(fill);
    let bg = palette.background.components();
    let fg = palette.foreground.components();
    let bg_contrast = contrast_ratio(fill_lum, relative_luminance(bg));
    let fg_contrast = contrast_ratio(fill_lum, relative_luminance(fg));

    let ink = if bg_contrast >= fg_contrast && bg_contrast >= 4.5 {
        bg
    } else if fg_contrast >= 4.5 {
        fg
    } else if fill_lum > 0.35 {
        [0.067, 0.075, 0.094, 1.0]
    } else {
        [1.0, 1.0, 1.0, 1.0]
    };
    [ink[0], ink[1], ink[2], 1.0]
}
