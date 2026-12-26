//! Native iOS 27 Liquid Glass optics, recipes, and surface specifications.
//!
//! Adapted from Glass-HQ/liquid-glass (MIT).
//! Copyright (c) 2026 Glass HQ.

pub mod optics;

pub use optics::{
    ColorMatrix3x4, GLASS_RECIPE_LEN, GlassGlow, GlassMaterial, GlassOutset, GlassRecipe,
    GlassRecipeCache, GlassSpec, MAX_PYRAMID_MIPS, apply_color_matrix, backdrop_density,
    bleed_matrix, mix_recipes, outset, pyramid_mip_levels, reach, tint_matrix, tone_matrix,
};
