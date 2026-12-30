use harbor_config::Palette;

use crate::snapshot::{CellAttrs, Color};

/// Computes glyph color using the built-in palette.
#[cfg(test)]
pub fn glyph_color(fg: Color, bg: Color, attrs: CellAttrs) -> [f32; 4] {
    glyph_color_with_palette(&Palette::default(), fg, bg, attrs)
}

/// Computes glyph color using an injected startup palette.
pub fn glyph_color_with_palette(
    palette: &Palette,
    fg: Color,
    bg: Color,
    attrs: CellAttrs,
) -> [f32; 4] {
    let mut color = if attrs.contains(CellAttrs::INVERSE) {
        if bg == Color::Default {
            let [red, green, blue, _] = palette.background.components();
            [red, green, blue, 1.0]
        } else {
            palette.resolve(bg)
        }
    } else {
        palette.resolve(fg)
    };
    if attrs.contains(CellAttrs::DIM) {
        color[3] *= 0.65;
    }
    color
}

const MIN_SELECTION_CONTRAST: f32 = 2.5;

fn srgb_channel_to_linear(channel: f32) -> f32 {
    let c = channel.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb_to_linear_rgb(rgba: [f32; 4]) -> [f32; 3] {
    [
        srgb_channel_to_linear(rgba[0]),
        srgb_channel_to_linear(rgba[1]),
        srgb_channel_to_linear(rgba[2]),
    ]
}

fn linear_relative_luminance(rgb: [f32; 3]) -> f32 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

fn contrast_ratio(l1: f32, l2: f32) -> f32 {
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

fn opaque_rgb(rgba: [f32; 4]) -> [f32; 4] {
    [rgba[0], rgba[1], rgba[2], 1.0]
}

/// Computes the effective monochrome foreground color for a cell, applying
/// `palette.selection_foreground` or automatic contrast protection when `selected`.
pub(in crate::render) fn effective_glyph_color(
    palette: &Palette,
    fg: Color,
    bg: Color,
    attrs: CellAttrs,
    selected: bool,
) -> [f32; 4] {
    let orig_fg = glyph_color_with_palette(palette, fg, bg, attrs);
    if !selected {
        return orig_fg;
    }
    if let Some(sel_fg) = palette.selection_foreground {
        return sel_fg.components();
    }
    let cell_bg = if attrs.contains(CellAttrs::INVERSE) {
        palette.resolve(fg)
    } else if bg != Color::Default {
        palette.resolve(bg)
    } else {
        palette.background.components()
    };
    let cell_bg_lin = srgb_to_linear_rgb(cell_bg);
    let sel = palette.selection.components();
    let sel_lin = srgb_to_linear_rgb(sel);
    let sel_alpha = sel[3].clamp(0.0, 1.0);
    let blended_lin = [
        sel_lin[0] * sel_alpha + cell_bg_lin[0] * (1.0 - sel_alpha),
        sel_lin[1] * sel_alpha + cell_bg_lin[1] * (1.0 - sel_alpha),
        sel_lin[2] * sel_alpha + cell_bg_lin[2] * (1.0 - sel_alpha),
    ];
    let bg_lum = linear_relative_luminance(blended_lin);
    let orig_lum = linear_relative_luminance(srgb_to_linear_rgb(orig_fg));
    if contrast_ratio(orig_lum, bg_lum) >= MIN_SELECTION_CONTRAST {
        return orig_fg;
    }
    let fg_candidate = opaque_rgb(palette.foreground.components());
    let bg_candidate = opaque_rgb(palette.background.components());
    let fg_contrast = contrast_ratio(
        linear_relative_luminance(srgb_to_linear_rgb(fg_candidate)),
        bg_lum,
    );
    let bg_contrast = contrast_ratio(
        linear_relative_luminance(srgb_to_linear_rgb(bg_candidate)),
        bg_lum,
    );
    if bg_contrast > fg_contrast {
        bg_candidate
    } else {
        fg_candidate
    }
}
