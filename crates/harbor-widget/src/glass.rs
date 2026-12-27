//! Native iOS 27 Liquid Glass optics, recipes, and surface specifications.
//!
//! Adapted from Glass-HQ/liquid-glass (MIT).
//! Copyright (c) 2026 Glass HQ.

pub mod motion;
pub mod optics;
pub mod tone;

pub use motion::{
    DESKTOP_MOUSE_ATTENUATION, Drift, DriftConfig, DriftInput, DriftOutput, Flex as GlassFlex,
    FlexConfig as GlassFlexConfig, FlexInput as GlassFlexInput, FlexOutput as GlassFlexOutput,
    Lens, LensConfig, LensInput, LensOutput, Morph, MorphConfig, MorphInput, MorphOutput,
    PointerKind, lowered_recipe,
};

pub use optics::{
    ColorMatrix3x4, DEFAULT_PROGRESSIVE_BLUR_RADIUS, GLASS_RECIPE_LEN, GlassGlow, GlassMaterial,
    GlassOutset, GlassRecipe, GlassRecipeCache, GlassShape, GlassSpec, LensContentSpec,
    MAX_GLASS_SHAPES, MAX_PYRAMID_MIPS, apply_color_matrix, backdrop_density, bleed_matrix,
    bleed_matrix_for_darkness, mix_recipes, outset, pyramid_mip_levels, reach, tint_matrix,
    tone_matrix, union_shape_bounds,
};
pub use tone::{
    AUTO_TONE_MAX_SHORTEST_SIDE_DP, AUTO_TONE_TRANSITION_SECS, AutoToneState,
    DARK_SCHEME_HYSTERESIS, GlassAppearanceMode, GlassTone, LIGHT_SCHEME_HYSTERESIS,
    compute_premultiplied_luma, evaluate_hysteresis, is_auto_tone_eligible,
};
