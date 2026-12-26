//! Canonical styling, color, decoration, backdrop material, icon, and theme facade.
//!
//! Application UI code should import visual tokens and decoration types from
//! this module (or [`crate::prelude`]) instead of reaching into internal
//! rendering paths such as `scene::primitive` or `widgets::backdrop_filter`.

pub use crate::decoration::{
    Border, BorderRadius, BoxDecoration, BoxShadow, ClipBehavior, DecorationError,
    NormalizedBorderRadius,
};
pub use crate::error::ConfigError;
pub use crate::glass::{
    AUTO_TONE_MAX_SHORTEST_SIDE_DP, AUTO_TONE_TRANSITION_SECS, ColorMatrix3x4,
    DEFAULT_PROGRESSIVE_BLUR_RADIUS, GlassAppearanceMode, GlassGlow, GlassMaterial, GlassOutset,
    GlassRecipe, GlassShape, GlassSpec, GlassTone, LensContentSpec, MAX_GLASS_SHAPES, mix_recipes,
    outset, reach, tint_matrix, tone_matrix,
};
pub use crate::icon::LucideIcon;
pub use crate::paint::{GradientError, GradientStop, LinearGradient, Paint};
pub use crate::scene::VisualTransform;
pub use crate::scene::primitive::Color;
pub use crate::theme::{
    AppearanceError, ColorConfigError, ControlBackdrop, ControlColors, ControlStyle,
    ControlVisualState, Theme, TooltipStyle,
};
pub use crate::widgets::backdrop_filter::{
    BackdropMaterial, BackdropRim, BackdropTone, EdgeRefraction,
};
