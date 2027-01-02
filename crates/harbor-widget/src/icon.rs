//! The bounded, built-in Lucide artwork used by Harbor controls.
//!
//! These icons are precompiled from the bundled SVGs into the quad renderer's
//! signed-distance functions. This is not a general SVG loader. The original
//! 24-unit viewBox, 2-unit strokes, round caps and joins are preserved; `Dot`
//! uses the equivalent filled 2-unit-radius disk for the unread indicator.
//! See `assets/lucide/LICENSE` for Lucide and Feather license notices.

/// Built-in vector icons, independent of system fonts and text metrics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LucideIcon {
    Terminal,
    Plus,
    X,
    Dot,
    ChevronUp,
    ChevronDown,
    ArrowLeft,
    Check,
    TriangleAlert,
    Radio,
    Bell,
    Ellipsis,
    CaseSensitive,
    Regex,
    Square,
    Columns2,
    Layers,
    Rows2,
    Grid2x2,
    LayoutPanelLeft,
    Equal,
    RotateCw,
    Pin,
}

impl LucideIcon {
    /// Original bundled SVG artwork. No network or installed font is needed.
    pub const fn svg_source(self) -> &'static str {
        match self {
            Self::Terminal => include_str!("../assets/lucide/terminal.svg"),
            Self::Plus => include_str!("../assets/lucide/plus.svg"),
            Self::X => include_str!("../assets/lucide/x.svg"),
            Self::Dot => include_str!("../assets/lucide/dot.svg"),
            Self::ChevronUp => include_str!("../assets/lucide/chevron-up.svg"),
            Self::ChevronDown => include_str!("../assets/lucide/chevron-down.svg"),
            Self::ArrowLeft => include_str!("../assets/lucide/arrow-left.svg"),
            Self::Check => include_str!("../assets/lucide/check.svg"),
            Self::TriangleAlert => include_str!("../assets/lucide/triangle-alert.svg"),
            Self::Radio => include_str!("../assets/lucide/radio.svg"),
            Self::Bell => include_str!("../assets/lucide/bell.svg"),
            Self::Ellipsis => include_str!("../assets/lucide/ellipsis.svg"),
            Self::CaseSensitive => include_str!("../assets/lucide/case-sensitive.svg"),
            Self::Regex => include_str!("../assets/lucide/regex.svg"),
            Self::Square => include_str!("../assets/lucide/square.svg"),
            Self::Columns2 => include_str!("../assets/lucide/columns-2.svg"),
            Self::Layers => include_str!("../assets/lucide/layers.svg"),
            Self::Rows2 => include_str!("../assets/lucide/rows-2.svg"),
            Self::Grid2x2 => include_str!("../assets/lucide/grid-2x2.svg"),
            Self::LayoutPanelLeft => include_str!("../assets/lucide/layout-panel-left.svg"),
            Self::Equal => include_str!("../assets/lucide/equal.svg"),
            Self::RotateCw => include_str!("../assets/lucide/rotate-cw.svg"),
            Self::Pin => include_str!("../assets/lucide/pin.svg"),
        }
    }

    // Modes 0..=2 are reserved for boxes, shadows and clip masks.
    pub(crate) const fn render_mode(self) -> u32 {
        match self {
            Self::Terminal => 3,
            Self::Plus => 4,
            Self::X => 5,
            Self::Dot => 6,
            Self::ChevronUp => 7,
            Self::ChevronDown => 8,
            Self::ArrowLeft => 9,
            Self::Check => 10,
            Self::TriangleAlert => 11,
            Self::Radio => 12,
            Self::Bell => 13,
            Self::Ellipsis => 14,
            Self::CaseSensitive => 15,
            Self::Regex => 16,
            Self::Square => 17,
            Self::Columns2 => 18,
            Self::Layers => 19,
            Self::Rows2 => 20,
            Self::Grid2x2 => 21,
            Self::LayoutPanelLeft => 22,
            Self::Equal => 23,
            Self::RotateCw => 24,
            Self::Pin => 25,
        }
    }
}
