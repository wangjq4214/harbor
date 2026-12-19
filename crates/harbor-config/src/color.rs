//! Configurable terminal color and palette types.

// ── Color ────────────────────────────────────────────────────────────────────

/// Terminal color value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Color {
    /// Use the terminal's default foreground/background.
    Default,
    /// Standard ANSI colors 0-7.
    Named(u8),
    /// Bright ANSI colors 0-7 (rendered as palette entries 8-15).
    Bright(u8),
    /// 256-color palette index 0-255.
    Indexed(u8),
    /// Truecolor RGB.
    Rgb(u8, u8, u8),
}

/// Normalized red/green/blue/alpha color used at rendering boundaries.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba([f32; 4]);

impl Rgba {
    pub const fn new(red: f32, green: f32, blue: f32, alpha: f32) -> Self {
        Self([red, green, blue, alpha])
    }

    pub const fn from_rgb8(red: u8, green: u8, blue: u8) -> Self {
        Self::from_rgba8(red, green, blue, u8::MAX)
    }

    pub const fn from_rgba8(red: u8, green: u8, blue: u8, alpha: u8) -> Self {
        Self([
            red as f32 / 255.0,
            green as f32 / 255.0,
            blue as f32 / 255.0,
            alpha as f32 / 255.0,
        ])
    }

    pub const fn components(self) -> [f32; 4] {
        self.0
    }
}

impl From<Rgba> for [f32; 4] {
    fn from(value: Rgba) -> Self {
        value.components()
    }
}

impl std::str::FromStr for Rgba {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let hex = value.strip_prefix('#').ok_or("color must start with '#'")?;
        if !hex.is_ascii() {
            return Err("color contains a non-hexadecimal digit");
        }
        if hex.len() != 6 && hex.len() != 8 {
            return Err("color must contain 6 or 8 hexadecimal digits");
        }
        let byte = |offset| {
            u8::from_str_radix(&hex[offset..offset + 2], 16)
                .map_err(|_| "color contains a non-hexadecimal digit")
        };
        Ok(Self::from_rgba8(
            byte(0)?,
            byte(2)?,
            byte(4)?,
            if hex.len() == 8 { byte(6)? } else { u8::MAX },
        ))
    }
}

/// Runtime terminal palette. Protocol colors remain semantic [`Color`] values
/// and are resolved only when a renderer needs concrete RGBA components.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub foreground: Rgba,
    pub background: Rgba,
    pub cursor: Rgba,
    pub selection: Rgba,
    pub selection_foreground: Option<Rgba>,
    pub normal: [Rgba; 8],
    pub bright: [Rgba; 8],
    /// Indexed slots 16-255; ANSI slots live only in `normal`/`bright`.
    pub extended: [Rgba; 240],
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            // Catppuccin Mocha terminal colors, following the official Alacritty port:
            // https://github.com/catppuccin/alacritty/blob/main/catppuccin-mocha.toml
            // Background and selection alpha follow Harbor's application defaults.
            foreground: Rgba::from_rgb8(0xcd, 0xd6, 0xf4),
            background: Rgba(crate::BACKGROUND),
            cursor: Rgba::from_rgba8(0xf5, 0xe0, 0xdc, 204),
            selection: Rgba(crate::SELECTION_COLOR),
            selection_foreground: None,
            normal: [
                Rgba::from_rgb8(0x45, 0x47, 0x5a),
                Rgba::from_rgb8(0xf3, 0x8b, 0xa8),
                Rgba::from_rgb8(0xa6, 0xe3, 0xa1),
                Rgba::from_rgb8(0xf9, 0xe2, 0xaf),
                Rgba::from_rgb8(0x89, 0xb4, 0xfa),
                Rgba::from_rgb8(0xf5, 0xc2, 0xe7),
                Rgba::from_rgb8(0x94, 0xe2, 0xd5),
                Rgba::from_rgb8(0xba, 0xc2, 0xde),
            ],
            bright: [
                Rgba::from_rgb8(0x58, 0x5b, 0x70),
                Rgba::from_rgb8(0xf3, 0x8b, 0xa8),
                Rgba::from_rgb8(0xa6, 0xe3, 0xa1),
                Rgba::from_rgb8(0xf9, 0xe2, 0xaf),
                Rgba::from_rgb8(0x89, 0xb4, 0xfa),
                Rgba::from_rgb8(0xf5, 0xc2, 0xe7),
                Rgba::from_rgb8(0x94, 0xe2, 0xd5),
                Rgba::from_rgb8(0xa6, 0xad, 0xc8),
            ],
            extended: std::array::from_fn(|index| default_extended_color(index as u8 + 16)),
        }
    }
}

impl Palette {
    /// Returns the authoritative indexed entry, including ANSI aliases.
    pub fn indexed(&self, index: u8) -> Rgba {
        match index {
            0..=7 => self.normal[index as usize],
            8..=15 => self.bright[(index - 8) as usize],
            _ => self.extended[(index - 16) as usize],
        }
    }

    /// Mutates the same slot used by semantic color resolution.
    pub fn indexed_mut(&mut self, index: u8) -> &mut Rgba {
        match index {
            0..=7 => &mut self.normal[index as usize],
            8..=15 => &mut self.bright[(index - 8) as usize],
            _ => &mut self.extended[(index - 16) as usize],
        }
    }

    /// Resolves a foreground/semantic color. [`Color::Default`] means the
    /// configured default foreground; default backgrounds are handled by the
    /// renderer's clear layer using [`Self::background`].
    pub fn resolve(&self, color: Color) -> [f32; 4] {
        match color {
            Color::Default => self.foreground.into(),
            Color::Named(n) => self
                .normal
                .get(n as usize)
                .copied()
                .unwrap_or(Rgba::from_rgb8(0, 0, 0))
                .into(),
            Color::Bright(n) => self
                .bright
                .get(n as usize)
                .copied()
                .unwrap_or(Rgba::from_rgb8(0, 0, 0))
                .into(),
            Color::Indexed(n) => self.indexed(n).into(),
            Color::Rgb(red, green, blue) => Rgba::from_rgb8(red, green, blue).into(),
        }
    }
}

fn default_extended_color(index: u8) -> Rgba {
    if index < 232 {
        let index = index - 16;
        let levels = [0, 95, 135, 175, 215, 255];
        Rgba::from_rgb8(
            levels[(index / 36) as usize],
            levels[((index % 36) / 6) as usize],
            levels[(index % 6) as usize],
        )
    } else {
        let value = 8 + (index - 232) * 10;
        Rgba::from_rgb8(value, value, value)
    }
}

impl Color {
    /// Resolves using the built-in default palette.
    ///
    /// New rendering code should prefer [`Palette::resolve`] with the palette
    /// supplied by application settings.
    pub fn to_rgba(self) -> [f32; 4] {
        Palette::default().resolve(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn indexed_mut_updates_normal_bright_and_extended_slots() {
        let mut palette = Palette::default();
        let red = Rgba::from_rgb8(0xaa, 0x11, 0x22);
        let cyan = Rgba::from_rgb8(0x33, 0xbb, 0xcc);
        let gray = Rgba::from_rgb8(0x44, 0x55, 0x66);

        *palette.indexed_mut(3) = red;
        *palette.indexed_mut(12) = cyan;
        *palette.indexed_mut(240) = gray;

        assert_eq!(palette.indexed(3), red);
        assert_eq!(palette.normal[3], red);
        assert_eq!(palette.indexed(12), cyan);
        assert_eq!(palette.bright[4], cyan);
        assert_eq!(palette.indexed(240), gray);
        assert_eq!(palette.extended[240 - 16], gray);
    }

    #[test]
    fn resolve_out_of_range_named_and_bright_fall_back_to_black() {
        let palette = Palette::default();
        let black = [0.0, 0.0, 0.0, 1.0];

        assert_eq!(palette.resolve(Color::Named(8)), black);
        assert_eq!(palette.resolve(Color::Named(255)), black);
        assert_eq!(palette.resolve(Color::Bright(8)), black);
        assert_eq!(palette.resolve(Color::Bright(200)), black);
    }

    #[test]
    fn rgba_from_str_parses_hex_and_rejects_malformed_strings() {
        assert_eq!(
            Rgba::from_str("#112233"),
            Ok(Rgba::from_rgb8(0x11, 0x22, 0x33))
        );
        assert_eq!(
            Rgba::from_str("#11223344"),
            Ok(Rgba::from_rgba8(0x11, 0x22, 0x33, 0x44))
        );

        for invalid in ["112233", "#123", "#1234567", "#gggggg", "#11223é"] {
            assert!(
                Rgba::from_str(invalid).is_err(),
                "expected error for {invalid:?}"
            );
        }
    }
}
