//! Semantic, configurable Liquid Glass surface styling without exposing
//! internal optical recipes, color matrices, or shader packing.

use crate::decoration::Border;
use crate::glass::{GlassAppearanceMode, GlassMaterial, GlassSpec};
use crate::scene::primitive::Color;

/// Semantic optical density variant for a Liquid Glass surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GlassVariant {
    /// Standard frosted Liquid Glass with richer blur, rim, and tone adaptation.
    #[default]
    Regular,
    /// Lighter, more transparent Liquid Glass suited for subtle pills and overlays.
    Clear,
}

/// Controls whether a Liquid Glass surface uses a fixed tone or adapts to
/// local backdrop luminance (`Auto`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GlassToneMode {
    /// Adapt tone asynchronously to local backdrop luminance when eligible
    /// (`shortest side <= 88 dp` and untinted), otherwise follow `base_dark`.
    #[default]
    Auto,
    /// Fixed light glass appearance.
    Light,
    /// Fixed dark glass appearance.
    Dark,
}

impl GlassToneMode {
    pub(crate) const fn to_appearance(self) -> GlassAppearanceMode {
        match self {
            Self::Auto => GlassAppearanceMode::Auto,
            Self::Light => GlassAppearanceMode::Light,
            Self::Dark => GlassAppearanceMode::Dark,
        }
    }

    pub(crate) const fn from_appearance(mode: GlassAppearanceMode) -> Self {
        match mode {
            GlassAppearanceMode::Auto => Self::Auto,
            GlassAppearanceMode::Light => Self::Light,
            GlassAppearanceMode::Dark => Self::Dark,
        }
    }
}

/// Resolved light/dark tone of an enclosing glass surface, exposed to descendants
/// via [`crate::view::BuildCx::glass_tone`] so foreground labels and icons
/// maintain contrast.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlassTone {
    /// Light glass surface (prefer dark foreground text/icons).
    Light,
    /// Dark glass surface (prefer light foreground text/icons).
    Dark,
}

impl GlassTone {
    /// Converts a boolean `dark` flag into a [`GlassTone`].
    pub const fn from_dark(dark: bool) -> Self {
        if dark { Self::Dark } else { Self::Light }
    }

    /// Returns `true` when this tone is [`GlassTone::Dark`].
    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }

    /// Returns the target `darkness` blend factor (`0.0` for `Light`, `1.0` for `Dark`).
    pub const fn darkness(self) -> f32 {
        match self {
            Self::Light => 0.0,
            Self::Dark => 1.0,
        }
    }
}

/// High-level semantic configuration for a Liquid Glass surface or control.
///
/// Encapsulates material variant, tone mode, optional tint, and opaque fallback
/// overrides while keeping internal optical recipes, color matrices, and shader
/// packing encapsulated inside `harbor-widget`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassStyle {
    pub variant: GlassVariant,
    pub tone: GlassToneMode,
    /// Base scheme used when `tone` is [`GlassToneMode::Auto`] (for hysteresis
    /// thresholds and fallback) as well as opaque fallback colors.
    pub base_dark: bool,
    pub tint: Option<Color>,
    /// Whether native glass rendering is enabled (`false` renders opaque fallback).
    pub enabled: bool,
    /// Optional explicit opaque fallback fill color when `enabled` is `false`.
    pub fallback_fill: Option<Color>,
    /// Optional explicit opaque fallback border when `enabled` is `false`.
    pub fallback_border: Option<Border>,
}

impl Default for GlassStyle {
    fn default() -> Self {
        Self::regular()
    }
}

impl GlassStyle {
    /// Creates a standard `Regular` glass style with `Auto` tone adaptation.
    pub const fn regular() -> Self {
        Self {
            variant: GlassVariant::Regular,
            tone: GlassToneMode::Auto,
            base_dark: true,
            tint: None,
            enabled: true,
            fallback_fill: None,
            fallback_border: None,
        }
    }

    /// Creates a lighter `Clear` glass style with `Auto` tone adaptation.
    pub const fn clear() -> Self {
        Self {
            variant: GlassVariant::Clear,
            ..Self::regular()
        }
    }

    /// Creates a fixed light `Regular` glass style.
    pub const fn light() -> Self {
        Self::regular().dark(false)
    }

    /// Creates a fixed dark `Regular` glass style.
    pub const fn dark_fixed() -> Self {
        Self::regular().dark(true)
    }

    /// Selects [`GlassVariant::Regular`] or [`GlassVariant::Clear`].
    pub const fn variant(mut self, variant: GlassVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Sets the tone mode (`Auto`, `Light`, or `Dark`).
    pub const fn tone(mut self, tone: GlassToneMode) -> Self {
        self.tone = tone;
        match tone {
            GlassToneMode::Light => self.base_dark = false,
            GlassToneMode::Dark => self.base_dark = true,
            GlassToneMode::Auto => {}
        }
        self
    }

    /// Enables asynchronous local luminance adaptation (`Auto Tone`) using `base_dark`
    /// as the base scheme.
    pub const fn auto_tone(mut self) -> Self {
        self.tone = GlassToneMode::Auto;
        self
    }

    /// Sets a fixed dark (`true`) or light (`false`) tone.
    pub const fn dark(mut self, dark: bool) -> Self {
        self.tone = if dark {
            GlassToneMode::Dark
        } else {
            GlassToneMode::Light
        };
        self.base_dark = dark;
        self
    }

    /// Sets the base scheme used for `Auto Tone` hysteresis and fallback styling
    /// without overriding `tone`.
    pub const fn base_dark(mut self, dark: bool) -> Self {
        self.base_dark = dark;
        self
    }

    /// Returns `true` when the resolved base tone is dark.
    pub const fn is_dark(self) -> bool {
        match self.tone {
            GlassToneMode::Light => false,
            GlassToneMode::Dark => true,
            GlassToneMode::Auto => self.base_dark,
        }
    }

    /// Applies an optional tint color to the glass surface.
    pub const fn tint(mut self, tint: Option<Color>) -> Self {
        self.tint = tint;
        self
    }

    /// Enables or disables glass rendering (`false` uses opaque fallback styling).
    pub const fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Overrides the opaque fallback fill color used when `enabled` is `false`.
    pub const fn fallback_fill(mut self, fill: Option<Color>) -> Self {
        self.fallback_fill = fill;
        self
    }

    /// Overrides the opaque fallback border used when `enabled` is `false`.
    pub const fn fallback_border(mut self, border: Option<Border>) -> Self {
        self.fallback_border = border;
        self
    }

    pub(crate) const fn to_spec(self) -> GlassSpec {
        let material = match self.variant {
            GlassVariant::Regular => GlassMaterial::Regular,
            GlassVariant::Clear => GlassMaterial::Clear,
        };
        GlassSpec::new(material, self.is_dark())
            .appearance(self.tone.to_appearance())
            .tint(self.tint)
    }

    pub(crate) const fn from_spec(spec: GlassSpec) -> Self {
        let variant = match spec.material {
            GlassMaterial::Clear => GlassVariant::Clear,
            GlassMaterial::Regular
            | GlassMaterial::Lens
            | GlassMaterial::Knob
            | GlassMaterial::Thumb => GlassVariant::Regular,
        };
        Self {
            variant,
            tone: GlassToneMode::from_appearance(spec.appearance),
            base_dark: spec.dark,
            tint: spec.tint,
            enabled: true,
            fallback_fill: None,
            fallback_border: None,
        }
    }
}
