//! Native iOS 27 Liquid Glass optics, recipes, and surface specifications.
//!
//! Adapted from Glass-HQ/liquid-glass (MIT).
//! Copyright (c) 2026 Glass HQ.

pub mod motion;
pub mod optics;
pub mod tone;

pub use motion::{
    Flex as GlassFlex, FlexConfig as GlassFlexConfig, FlexInput as GlassFlexInput, Lens,
    LensConfig, LensInput, PointerKind,
};

pub use optics::{
    DEFAULT_PROGRESSIVE_BLUR_RADIUS, GlassGlow, GlassMaterial, GlassRecipe, GlassRecipeCache,
    GlassShape, GlassSpec, LensContentSpec, MAX_GLASS_SHAPES, bleed_matrix_for_darkness,
    expanded_outset, extra_outset_for_effects, mix_recipes, outset, pyramid_mip_levels, reach,
    tint_matrix, tone_matrix, union_shape_bounds,
};
pub use tone::{
    AutoToneState, GlassAppearanceMode, compute_premultiplied_luma, is_auto_tone_eligible,
};
