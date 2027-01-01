//! iOS 27 Liquid Glass optical recipes, size interpolation, 3x4 color matrices,
//! outset/reach bounds, and backdrop pyramid density helpers.
//!
//! Optics model and recipe structure adapted from Glass-HQ/liquid-glass (MIT).
//!
//! Copyright (c) 2026 Glass HQ
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

use super::recipes::{
    CLEAR_DARK_LARGE, CLEAR_DARK_SMALL, CLEAR_LIGHT_LARGE, CLEAR_LIGHT_SMALL, KNOB_DARK,
    KNOB_LIGHT, LENS_DARK, LENS_LIGHT, REGULAR_DARK_LARGE, REGULAR_DARK_SMALL, REGULAR_LIGHT_LARGE,
    REGULAR_LIGHT_SMALL, THUMB_DARK, THUMB_LIGHT,
};
use crate::DecorationError;
use crate::layout::{Point, Rect};
use crate::scene::primitive::Color;
use hashbrown::HashMap;

/// Maximum number of Mipmap levels generated in the shared blur pyramid.
pub const MAX_PYRAMID_MIPS: u32 = 7;

/// Maximum number of rounded shapes melted together in a single `GlassGroup` primitive.
pub const MAX_GLASS_SHAPES: usize = 8;

/// Default peak blur radius (in logical dp) at the outer edge of a `ProgressiveBlur` band.
pub const DEFAULT_PROGRESSIVE_BLUR_RADIUS: f32 = 12.0;

/// Single rounded rectangle entry inside a multi-shape [`crate::scene::primitive::Primitive::Glass`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassShape {
    pub rect: Rect,
    pub corner_radii: [f32; 4],
}

impl GlassShape {
    pub const fn new(rect: Rect, corner_radii: [f32; 4]) -> Self {
        Self { rect, corner_radii }
    }
}

/// Computes the union bounding box of a slice of [`GlassShape`]s.
/// Returns `None` if no shape has finite positive dimensions.
pub fn union_shape_bounds(shapes: &[GlassShape]) -> Option<Rect> {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut any = false;
    for shape in shapes {
        let size = shape.rect.size();
        if !shape.rect.min.x.is_finite()
            || !shape.rect.min.y.is_finite()
            || !shape.rect.max.x.is_finite()
            || !shape.rect.max.y.is_finite()
            || size.width <= 0.0
            || size.height <= 0.0
        {
            continue;
        }
        min_x = min_x.min(shape.rect.min.x);
        min_y = min_y.min(shape.rect.min.y);
        max_x = max_x.max(shape.rect.max.x);
        max_y = max_y.max(shape.rect.max.y);
        any = true;
    }
    any.then_some(Rect {
        min: Point::new(min_x, min_y),
        max: Point::new(max_x, max_y),
    })
}

/// Number of `f32` scalars in a flattened [`GlassRecipe`].
pub const GLASS_RECIPE_LEN: usize = 31;

/// Lower bound of shortest-side size interpolation (small controls, in logical dp).
pub const SMALL_SURFACE_SIDE_DP: f32 = 64.0;

/// Upper bound of shortest-side size interpolation (large panels, in logical dp).
pub const LARGE_SURFACE_SIDE_DP: f32 = 160.0;

/// Row-major 3×4 affine RGB color transform matrix applied in sRGB space:
/// `out.c = dot(m[c].xyz, in.rgb) + m[c].w`.
pub type ColorMatrix3x4 = [[f32; 4]; 3];

/// Identity 3×4 color matrix.
pub const IDENTITY_COLOR_MATRIX: ColorMatrix3x4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

/// Material family selecting the iOS 27 optical recipe curve.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GlassMaterial {
    /// Standard frosted/refractive glass for floating islands, chrome, and cards.
    #[default]
    Regular,
    /// High-clarity glass with lighter blur and crisper edge refraction.
    Clear,
    /// Lifted interactive magnifier lens (e.g. segmented control / switch thumb).
    Lens,
    /// Compact tactile knob glass (e.g. slider handle).
    Knob,
    /// Compact pill thumb glass.
    Thumb,
}

macro_rules! define_glass_recipe {
    (
        $(
            $(#[$doc:meta])*
            $field:ident : $idx:expr, $key:literal, $non_neg:expr
        ),+ $(,)?
    ) => {
        /// Flat, linearly interpolable iOS 27 optical parameters for a glass surface.
        ///
        /// All spatial fields are in logical dp unless otherwise noted.
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct GlassRecipe {
            $(
                $(#[$doc])*
                pub $field: f32,
            )+
        }

        impl GlassRecipe {
            /// Packs the recipe into a flat deterministic `f32` vector for interpolation.
            pub const fn to_vec_array(self) -> [f32; GLASS_RECIPE_LEN] {
                [$(self.$field),+]
            }

            /// Reconstructs a [`GlassRecipe`] from its flat `f32` vector.
            pub const fn from_vec_array(v: [f32; GLASS_RECIPE_LEN]) -> Self {
                Self { $($field: v[$idx]),+ }
            }

            /// Returns true when every parameter in the recipe is finite.
            #[cfg(test)]
            pub fn is_finite(&self) -> bool {
                self.to_vec_array().iter().all(|v| v.is_finite())
            }

            /// Validates finiteness and non-negative spatial bounds.
            pub fn validate(self) -> Result<Self, DecorationError> {
                let fields = [$(($key, self.$field, $non_neg)),+];
                for (field, value, non_negative) in fields {
                    if !value.is_finite() {
                        return Err(DecorationError::NonFinite { field });
                    }
                    if non_negative && value < 0.0 {
                        return Err(DecorationError::Negative { field });
                    }
                }
                Ok(self)
            }
        }
    };
}

define_glass_recipe! {
    /// Interior/center blur radius (dp).
    blur_center: 0, "glass.blur_center", true,
    /// Outer edge blur radius near `d = 0` (dp).
    blur_edge: 1, "glass.blur_edge", true,
    /// Depth from boundary over which blur transitions from edge to center (dp).
    blur_depth: 2, "glass.blur_depth", true,
    /// Inner refraction band width (dp).
    refract_inner_width: 3, "glass.refract_inner_width", true,
    /// Inner refraction peak displacement (dp).
    refract_inner_strength: 4, "glass.refract_inner_strength", true,
    /// Outer edge refraction band width (dp).
    refract_outer_width: 5, "glass.refract_outer_width", true,
    /// Outer edge refraction peak displacement (dp).
    refract_outer_strength: 6, "glass.refract_outer_strength", true,
    /// Center-leaning normal bias (`0..=1`) creating dome-like lens curvature.
    ovalization: 7, "glass.ovalization", true,
    /// Edge color bleed mix factor (`0..=1`) pulling outside hue into the rim.
    bleed_amount: 8, "glass.bleed_amount", true,
    /// Depth from edge over which color bleed decays (dp).
    bleed_width: 9, "glass.bleed_width", true,
    /// Distance outside boundary sampled for color bleed (dp).
    bleed_offset: 10, "glass.bleed_offset", true,
    /// Additive sRGB tone lift.
    tone_lift: 11, "glass.tone_lift", false,
    /// Multiplicative sRGB contrast/gain slope.
    tone_gain: 12, "glass.tone_gain", false,
    /// sRGB saturation multiplier (`1.0` = neutral, `> 1.0` = vibrant).
    tone_saturation: 13, "glass.tone_saturation", true,
    /// Edge bleed saturation multiplier.
    bleed_saturation: 14, "glass.bleed_saturation", true,
    /// Top directional specular lobe gain.
    rim_top_gain: 15, "glass.rim_top_gain", true,
    /// Bottom bounce specular lobe gain.
    rim_bottom_gain: 16, "glass.rim_bottom_gain", true,
    /// Saturation boost applied to vivid rim highlights.
    rim_saturation: 17, "glass.rim_saturation", true,
    /// Inner rim stroke width (dp).
    rim_width: 18, "glass.rim_width", true,
    /// Broad soft diffuse rim lobe intensity.
    rim_diffuse: 19, "glass.rim_diffuse", true,
    /// Outward hairline opacity just outside `d = 0`.
    hairline_opacity: 20, "glass.hairline_opacity", true,
    /// Outward hairline thickness (dp).
    hairline_width: 21, "glass.hairline_width", true,
    /// Integrated inner shadow ring opacity just inside `d = 0`.
    ring_opacity: 22, "glass.ring_opacity", true,
    /// Integrated inner shadow ring width (dp).
    ring_width: 23, "glass.ring_width", true,
    /// Soft outer drop shadow peak opacity.
    shadow_opacity: 24, "glass.shadow_opacity", true,
    /// Soft outer drop shadow blur radius (dp).
    shadow_blur: 25, "glass.shadow_blur", true,
    /// Soft outer drop shadow vertical offset (dp).
    shadow_offset_y: 26, "glass.shadow_offset_y", false,
    /// Uniform surface lift when interactive pointer glow is active.
    glow_lift: 27, "glass.glow_lift", true,
    /// Radial Gaussian spot intensity at pointer position.
    glow_spot: 28, "glass.glow_spot", true,
    /// Radial Gaussian spot radius (dp).
    glow_radius: 29, "glass.glow_radius", true,
    /// Apple continuous-curvature Squircle exponent (`~4.0..=5.0`).
    squircle_n: 30, "glass.squircle_n", true,
}

impl GlassRecipe {
    /// Resolves the iOS 27 optical recipe for `(material, shortest_side_dp, dark)`,
    /// smoothly interpolating between small-control (`<= 64 dp`) and large-panel (`>= 160 dp`) optics.
    pub fn for_surface(material: GlassMaterial, shortest_side_dp: f32, dark: bool) -> Self {
        let side = if shortest_side_dp.is_finite() {
            shortest_side_dp.max(0.0)
        } else {
            SMALL_SURFACE_SIDE_DP
        };
        let t = ((side - SMALL_SURFACE_SIDE_DP) / (LARGE_SURFACE_SIDE_DP - SMALL_SURFACE_SIDE_DP))
            .clamp(0.0, 1.0);
        let (small, large) = match (material, dark) {
            (GlassMaterial::Regular, true) => (REGULAR_DARK_SMALL, REGULAR_DARK_LARGE),
            (GlassMaterial::Regular, false) => (REGULAR_LIGHT_SMALL, REGULAR_LIGHT_LARGE),
            (GlassMaterial::Clear, true) => (CLEAR_DARK_SMALL, CLEAR_DARK_LARGE),
            (GlassMaterial::Clear, false) => (CLEAR_LIGHT_SMALL, CLEAR_LIGHT_LARGE),
            (GlassMaterial::Lens, true) => (LENS_DARK, LENS_DARK),
            (GlassMaterial::Lens, false) => (LENS_LIGHT, LENS_LIGHT),
            (GlassMaterial::Knob, true) => (KNOB_DARK, KNOB_DARK),
            (GlassMaterial::Knob, false) => (KNOB_LIGHT, KNOB_LIGHT),
            (GlassMaterial::Thumb, true) => (THUMB_DARK, THUMB_DARK),
            (GlassMaterial::Thumb, false) => (THUMB_LIGHT, THUMB_LIGHT),
        };
        mix_recipes(&small, &large, t)
    }

    /// Resolves a linearly blended [`GlassRecipe`] between the light (`darkness == 0.0`)
    /// and dark (`darkness == 1.0`) recipes for a surface of `shortest_side_dp`.
    pub fn for_surface_with_darkness(
        material: GlassMaterial,
        shortest_side_dp: f32,
        darkness: f32,
    ) -> Self {
        let d = if darkness.is_finite() {
            darkness.clamp(0.0, 1.0)
        } else {
            1.0
        };
        if d <= 0.0 {
            return Self::for_surface(material, shortest_side_dp, false);
        }
        if d >= 1.0 {
            return Self::for_surface(material, shortest_side_dp, true);
        }
        let light = Self::for_surface(material, shortest_side_dp, false);
        let dark = Self::for_surface(material, shortest_side_dp, true);
        mix_recipes(&light, &dark, d)
    }
}

/// Linearly interpolates every parameter between two [`GlassRecipe`] values.
///
/// `t` is clamped to `[0.0, 1.0]`. Non-finite `t` defaults to `0.0`.
pub fn mix_recipes(from: &GlassRecipe, to: &GlassRecipe, t: f32) -> GlassRecipe {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let a = from.to_vec_array();
    let b = to.to_vec_array();
    let mut out = [0.0f32; GLASS_RECIPE_LEN];
    for i in 0..GLASS_RECIPE_LEN {
        out[i] = a[i] + (b[i] - a[i]) * t;
    }
    GlassRecipe::from_vec_array(out)
}

// ── iOS 27 Measured Material Baselines ──────────────────────────────────────

// ── 3×4 Color Matrix Helpers ────────────────────────────────────────────────

const LUMA_R: f32 = 0.2126;
const LUMA_G: f32 = 0.7152;
const LUMA_B: f32 = 0.0722;

fn saturation_gain_lift_matrix(saturation: f32, gain: f32, lift: f32) -> ColorMatrix3x4 {
    let s = saturation.clamp(0.0, 3.0);
    let g = gain.clamp(0.0, 3.0);
    let l = lift.clamp(-1.0, 1.0);
    let sr = (1.0 - s) * LUMA_R;
    let sg = (1.0 - s) * LUMA_G;
    let sb = (1.0 - s) * LUMA_B;
    [
        [(sr + s) * g, sg * g, sb * g, l],
        [sr * g, (sg + s) * g, sb * g, l],
        [sr * g, sg * g, (sb + s) * g, l],
    ]
}

/// Computes the 3×4 sRGB tone matrix combining saturation vibrancy, contrast gain, and lift.
pub fn tone_matrix(recipe: &GlassRecipe) -> ColorMatrix3x4 {
    saturation_gain_lift_matrix(recipe.tone_saturation, recipe.tone_gain, recipe.tone_lift)
}

/// Computes the 3×4 sRGB matrix applied to outside-boundary color bleed samples.
pub fn bleed_matrix(recipe: &GlassRecipe, dark: bool) -> ColorMatrix3x4 {
    bleed_matrix_for_darkness(recipe, if dark { 1.0 } else { 0.0 })
}

/// Computes the 3×4 sRGB bleed matrix interpolated continuously for `darkness` in `0.0..=1.0`.
pub fn bleed_matrix_for_darkness(recipe: &GlassRecipe, darkness: f32) -> ColorMatrix3x4 {
    let d = if darkness.is_finite() {
        darkness.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let lift = 0.05 + (0.02 - 0.05) * d;
    let gain = 0.94 + (0.96 - 0.94) * d;
    saturation_gain_lift_matrix(recipe.bleed_saturation, gain, lift)
}

/// Converts a linear RGB channel to sRGB `[0, 1]`.
pub(crate) fn linear_to_srgb_channel(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// Computes a luminance-adaptive 3×4 sRGB tint matrix.
///
/// When `tint` is `None` or has zero alpha, returns [`IDENTITY_COLOR_MATRIX`].
/// `backdrop_luma` (`0.0..=1.0`) adapts tint opacity and contrast preservation so
/// tinted glass stays legible on both dark and bright backdrops.
pub fn tint_matrix(tint: Option<Color>, dark: bool, backdrop_luma: f32) -> ColorMatrix3x4 {
    let Some(color) = tint else {
        return IDENTITY_COLOR_MATRIX;
    };
    if !color.is_finite() || color.a <= 0.0 {
        return IDENTITY_COLOR_MATRIX;
    }
    let luma = if backdrop_luma.is_finite() {
        backdrop_luma.clamp(0.0, 1.0)
    } else if dark {
        0.2
    } else {
        0.8
    };
    let tr = linear_to_srgb_channel(color.r);
    let tg = linear_to_srgb_channel(color.g);
    let tb = linear_to_srgb_channel(color.b);
    let base_alpha = color.a.clamp(0.0, 0.95);
    // Slightly boost tint visibility when backdrop luminance opposes the current scheme.
    let luma_adapt = if dark {
        1.0 + 0.25 * luma
    } else {
        1.0 + 0.25 * (1.0 - luma)
    };
    let mix_a = (base_alpha * luma_adapt).clamp(0.0, 0.95);
    let keep = 1.0 - mix_a;
    // Blend underlying sRGB toward tint while retaining a mild chroma pull.
    [
        [keep, 0.0, 0.0, tr * mix_a],
        [0.0, keep, 0.0, tg * mix_a],
        [0.0, 0.0, keep, tb * mix_a],
    ]
}

/// Evaluates a 3×4 color matrix on an sRGB `[r, g, b]` triple, clamping to `[0, 1]`.
#[cfg(test)]
pub fn apply_color_matrix(rgb: [f32; 3], m: &ColorMatrix3x4) -> [f32; 3] {
    [
        (m[0][0] * rgb[0] + m[0][1] * rgb[1] + m[0][2] * rgb[2] + m[0][3]).clamp(0.0, 1.0),
        (m[1][0] * rgb[0] + m[1][1] * rgb[1] + m[1][2] * rgb[2] + m[1][3]).clamp(0.0, 1.0),
        (m[2][0] * rgb[0] + m[2][1] * rgb[1] + m[2][2] * rgb[2] + m[2][3]).clamp(0.0, 1.0),
    ]
}

// ── Outset, Reach & Pyramid Density Helpers ─────────────────────────────────

/// Layout-neutral visual outset (in logical dp) required outside a glass shape
/// to render its soft drop shadow and outward hairline without clipping.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlassOutset {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl GlassOutset {
    /// Expands all four outset extents uniformly by `extra`.
    pub const fn expand_uniform(self, extra: f32) -> Self {
        Self {
            top: self.top + extra,
            right: self.right + extra,
            bottom: self.bottom + extra,
            left: self.left + extra,
        }
    }

    /// Expands a logical rectangle by this outset.
    pub fn expand_rect(self, rect: Rect) -> Rect {
        Rect {
            min: Point::new(rect.min.x - self.left, rect.min.y - self.top),
            max: Point::new(rect.max.x + self.right, rect.max.y + self.bottom),
        }
    }

    /// Largest single-side outset in logical dp.
    pub fn max_extent(self) -> f32 {
        self.top.max(self.right).max(self.bottom).max(self.left)
    }

    /// Returns true if all outset extents are finite and non-negative.
    #[cfg(test)]
    pub fn is_valid(self) -> bool {
        self.top.is_finite()
            && self.right.is_finite()
            && self.bottom.is_finite()
            && self.left.is_finite()
            && self.top >= 0.0
            && self.right >= 0.0
            && self.bottom >= 0.0
            && self.left >= 0.0
    }
}

/// Computes the layout-neutral visual outset (in logical dp) for `recipe` at DPI `scale`.
///
/// Covers the soft outer drop shadow (`~2.25 * shadow_blur + shadow_offset_y`),
/// outward hairline (`hairline_width`), and a 1-physical-pixel AA safety margin.
pub fn outset(recipe: &GlassRecipe, scale: f32) -> GlassOutset {
    let safe_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let aa_dp = 1.0 / safe_scale;
    let hairline = if recipe.hairline_opacity > 0.0 {
        recipe.hairline_width.max(0.0) + aa_dp
    } else {
        aa_dp
    };
    let shadow_radius = if recipe.shadow_opacity > 0.0 {
        recipe.shadow_blur.max(0.0) * 2.25
    } else {
        0.0
    };
    let offset_y = if recipe.shadow_opacity > 0.0 {
        recipe.shadow_offset_y
    } else {
        0.0
    };
    let horiz = shadow_radius.max(hairline);
    let top = (shadow_radius - offset_y).max(hairline);
    let bottom = (shadow_radius + offset_y).max(hairline);
    GlassOutset {
        top,
        right: horiz,
        bottom,
        left: horiz,
    }
}

/// Computes the backdrop sampling reach (in logical dp) outside the glass shape
/// needed so the Mipmap pyramid crop covers blur, dual-ray refraction, and edge bleed.
pub fn reach(recipe: &GlassRecipe, scale: f32) -> f32 {
    let out = outset(recipe, scale).max_extent();
    let blur_support = recipe.blur_center.max(recipe.blur_edge).max(0.0) * 2.5;
    let refract_support =
        recipe.refract_inner_strength.max(0.0) + recipe.refract_outer_strength.max(0.0);
    let bleed_support = if recipe.bleed_amount > 0.0 {
        recipe.bleed_offset.max(0.0)
    } else {
        0.0
    };
    out.max(blur_support)
        .max(refract_support)
        .max(bleed_support)
        .min(128.0)
}

/// Computes the extra visual outset (in logical dp) required by `melt` and `soft` SDF effects.
pub fn extra_outset_for_effects(melt: f32, soft: f32) -> f32 {
    let m = if melt.is_finite() { melt.max(0.0) } else { 0.0 };
    let s = if soft.is_finite() { soft.max(0.0) } else { 0.0 };
    (m * 0.25 + s * 0.5).min(64.0)
}

/// Computes the visual outset and backdrop sampling reach including `melt`/`soft` expansion.
pub fn expanded_outset(
    recipe: &GlassRecipe,
    melt: f32,
    soft: f32,
    scale: f32,
) -> (GlassOutset, f32) {
    let mut out = outset(recipe, scale);
    let mut reach_dp = reach(recipe, scale);
    let extra = extra_outset_for_effects(melt, soft);
    if extra > 0.0 {
        out = out.expand_uniform(extra);
        reach_dp = (reach_dp + extra).min(128.0);
    }
    (out, reach_dp)
}

/// Effective backdrop pyramid density multiplier for a given DPI `scale`.
pub fn backdrop_density(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.5, 4.0)
    } else {
        1.0
    }
}

/// Number of mip levels (`1..=MAX_PYRAMID_MIPS`) for a pyramid texture of `(width, height)`.
pub fn pyramid_mip_levels(width: u32, height: u32) -> u32 {
    let max_dim = width.max(height).max(1);
    let full_chain = 32 - max_dim.leading_zeros();
    full_chain.clamp(1, MAX_PYRAMID_MIPS)
}

// ── Cached Recipe Generation ────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct RecipeCacheKey {
    material: GlassMaterial,
    /// Shortest side quantized to 0.5 dp buckets.
    side_half_dp: u32,
    dark: bool,
    /// Scale quantized to 1/100th.
    scale_centi: u32,
}

/// Cached per-`(material, side, dark, scale)` optical bundle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CachedGlassOptics {
    pub recipe: GlassRecipe,
    pub tone: ColorMatrix3x4,
    pub bleed: ColorMatrix3x4,
    pub outset: GlassOutset,
    pub reach: f32,
}

/// Caches computed [`GlassRecipe`], color matrices, outset, and reach per
/// `(material, side, dark, scale)` to avoid redundant work on steady frames.
#[derive(Default)]
pub struct GlassRecipeCache {
    entries: HashMap<RecipeCacheKey, CachedGlassOptics>,
}

const MAX_RECIPE_CACHE_ENTRIES: usize = 256;

impl GlassRecipeCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get_or_compute(
        &mut self,
        material: GlassMaterial,
        shortest_side_dp: f32,
        dark: bool,
        scale: f32,
    ) -> CachedGlassOptics {
        let key = RecipeCacheKey {
            material,
            side_half_dp: (shortest_side_dp.clamp(0.0, 2048.0) * 2.0).round() as u32,
            dark,
            scale_centi: (backdrop_density(scale) * 100.0).round() as u32,
        };
        if let Some(&cached) = self.entries.get(&key) {
            return cached;
        }
        if self.entries.len() >= MAX_RECIPE_CACHE_ENTRIES {
            self.entries.clear();
        }
        let recipe = GlassRecipe::for_surface(material, shortest_side_dp, dark);
        let computed = CachedGlassOptics {
            recipe,
            tone: tone_matrix(&recipe),
            bleed: bleed_matrix(&recipe, dark),
            outset: outset(&recipe, scale),
            reach: reach(&recipe, scale),
        };
        self.entries.insert(key, computed);
        computed
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

// ── Interactive Glow & Surface Spec ─────────────────────────────────────────

/// Interactive pointer/touch glow state in logical coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassGlow {
    /// Pointer position in logical window coordinates.
    pub position: Point,
    /// Glow intensity (`0.0..=1.0`). Zero disables pointer glow.
    pub intensity: f32,
}

impl Default for GlassGlow {
    fn default() -> Self {
        Self::NONE
    }
}

impl GlassGlow {
    pub const NONE: Self = Self {
        position: Point::ZERO,
        intensity: 0.0,
    };

    pub fn new(position: Point, intensity: f32) -> Result<Self, DecorationError> {
        if !position.x.is_finite() || !position.y.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "glass.glow.position",
            });
        }
        if !intensity.is_finite() {
            return Err(DecorationError::NonFinite {
                field: "glass.glow.intensity",
            });
        }
        if intensity < 0.0 {
            return Err(DecorationError::Negative {
                field: "glass.glow.intensity",
            });
        }
        Ok(Self {
            position,
            intensity: intensity.clamp(0.0, 1.0),
        })
    }
}

/// Foreground content refraction & 7-tap RGB chromatic edge fringe parameters
/// for a lifted `Lens` primitive backed by a scoped `uContent` scratch texture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensContentSpec {
    /// Independent edge refraction displacement applied to captured `uContent` (in logical dp).
    pub content_refract: f32,
    /// Magnification scale applied around the lens center to captured `uContent` (`> 0.0`, e.g. `1.12`).
    pub content_scale: f32,
    /// 7-tap RGB chromatic edge fringe intensity (`0.0..=1.0`).
    pub fringe: f32,
    /// Width of the outer chromatic fringe band from the lens boundary (in logical dp).
    pub fringe_width: f32,
}

impl Default for LensContentSpec {
    fn default() -> Self {
        Self {
            content_refract: 8.5,
            content_scale: 1.12,
            fringe: 0.78,
            fringe_width: 10.0,
        }
    }
}

impl LensContentSpec {
    #[cfg(test)]
    pub fn new(
        content_refract: f32,
        content_scale: f32,
        fringe: f32,
        fringe_width: f32,
    ) -> Result<Self, DecorationError> {
        let spec = Self {
            content_refract,
            content_scale,
            fringe,
            fringe_width,
        };
        spec.validate()
    }

    pub fn validate(self) -> Result<Self, DecorationError> {
        for (field, value) in [
            ("lens.content_refract", self.content_refract),
            ("lens.content_scale", self.content_scale),
            ("lens.fringe", self.fringe),
            ("lens.fringe_width", self.fringe_width),
        ] {
            if !value.is_finite() {
                return Err(DecorationError::NonFinite { field });
            }
        }
        if self.content_refract < 0.0 {
            return Err(DecorationError::Negative {
                field: "lens.content_refract",
            });
        }
        if self.content_scale <= 0.0 {
            return Err(DecorationError::Negative {
                field: "lens.content_scale",
            });
        }
        if self.fringe < 0.0 {
            return Err(DecorationError::Negative {
                field: "lens.fringe",
            });
        }
        if self.fringe_width < 0.0 {
            return Err(DecorationError::Negative {
                field: "lens.fringe_width",
            });
        }
        Ok(Self {
            content_refract: self.content_refract.min(64.0),
            content_scale: self.content_scale.clamp(0.25, 4.0),
            fringe: self.fringe.clamp(0.0, 1.0),
            fringe_width: self.fringe_width.min(64.0),
        })
    }
}

/// High-level specification for a native iOS 27 Liquid Glass surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassSpec {
    pub material: GlassMaterial,
    /// Base scheme (`true` = dark, `false` = light). For [`crate::glass::GlassAppearanceMode::Auto`],
    /// selects the hysteresis threshold band (`[0.7, 0.9]` when dark, `[0.1, 0.3]` when light)
    /// and the fallback tone for ineligible surfaces.
    pub dark: bool,
    /// Controls fixed `Light`/`Dark` tone vs. asynchronous local luminance `Auto` adaptation.
    pub appearance: crate::glass::GlassAppearanceMode,
    /// Optional continuous darkness blend factor (`0.0` = light, `1.0` = dark).
    pub darkness: Option<f32>,
    pub tint: Option<Color>,
    /// Optional explicit recipe override (e.g. interpolated `Lens` or `Auto Tone` blend).
    pub recipe_override: Option<GlassRecipe>,
    /// Interactive pointer glow (uniform lift + radial Gaussian spot).
    pub glow: GlassGlow,
    /// Optional foreground `uContent` refraction and 7-tap RGB chromatic edge fringe
    /// for a lifted `Lens` inside a [`crate::LensContentCapture`] scope.
    pub lens_content: Option<LensContentSpec>,
}

impl Default for GlassSpec {
    fn default() -> Self {
        Self::new(GlassMaterial::Regular, true)
    }
}

impl GlassSpec {
    pub const fn new(material: GlassMaterial, dark: bool) -> Self {
        Self {
            material,
            dark,
            appearance: if dark {
                crate::glass::GlassAppearanceMode::Dark
            } else {
                crate::glass::GlassAppearanceMode::Light
            },
            darkness: None,
            tint: None,
            recipe_override: None,
            glow: GlassGlow::NONE,
            lens_content: None,
        }
    }

    #[cfg(test)]
    pub const fn regular(dark: bool) -> Self {
        Self::new(GlassMaterial::Regular, dark)
    }

    #[cfg(test)]
    pub const fn lens(dark: bool) -> Self {
        Self::new(GlassMaterial::Lens, dark)
    }

    /// Sets the appearance mode (`Auto`, `Light`, or `Dark`).
    ///
    /// For `Light` and `Dark`, updates `dark` accordingly. For `Auto`, preserves `dark`
    /// as the base scheme for hysteresis thresholds.
    pub const fn appearance(mut self, mode: crate::glass::GlassAppearanceMode) -> Self {
        self.appearance = mode;
        match mode {
            crate::glass::GlassAppearanceMode::Light => self.dark = false,
            crate::glass::GlassAppearanceMode::Dark => self.dark = true,
            crate::glass::GlassAppearanceMode::Auto => {}
        }
        self
    }

    pub const fn tint(mut self, tint: Option<Color>) -> Self {
        self.tint = tint;
        self
    }

    #[cfg(test)]
    pub const fn recipe(mut self, recipe: GlassRecipe) -> Self {
        self.recipe_override = Some(recipe);
        self
    }

    pub const fn glow(mut self, glow: GlassGlow) -> Self {
        self.glow = glow;
        self
    }

    /// Configures scoped foreground `uContent` refraction and 7-tap RGB chromatic edge fringe.
    pub const fn lens_content(mut self, spec: Option<LensContentSpec>) -> Self {
        self.lens_content = spec;
        self
    }

    /// Effective continuous darkness factor (`0.0..=1.0`).
    pub fn effective_darkness(&self) -> f32 {
        match self.darkness {
            Some(d) if d.is_finite() => d.clamp(0.0, 1.0),
            _ => {
                if self.dark {
                    1.0
                } else {
                    0.0
                }
            }
        }
    }

    /// Resolves the effective [`GlassRecipe`] for a surface of `shortest_side_dp`.
    pub fn resolve_recipe(&self, shortest_side_dp: f32) -> GlassRecipe {
        self.recipe_override.unwrap_or_else(|| {
            GlassRecipe::for_surface_with_darkness(
                self.material,
                shortest_side_dp,
                self.effective_darkness(),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_material_recipes_are_finite_and_valid_across_sizes_and_modes() {
        for material in [
            GlassMaterial::Regular,
            GlassMaterial::Clear,
            GlassMaterial::Lens,
            GlassMaterial::Knob,
            GlassMaterial::Thumb,
        ] {
            for dark in [false, true] {
                for side in [0.0, 32.0, 64.0, 96.0, 112.0, 160.0, 320.0] {
                    let recipe = GlassRecipe::for_surface(material, side, dark);
                    assert!(
                        recipe.is_finite(),
                        "{material:?} dark={dark} side={side} not finite"
                    );
                    assert!(
                        recipe.validate().is_ok(),
                        "{material:?} dark={dark} side={side} failed validation"
                    );
                }
            }
        }
    }

    #[test]
    fn size_interpolation_clamps_below_64_and_above_160_and_interpolates_linearly() {
        for material in [GlassMaterial::Regular, GlassMaterial::Clear] {
            for dark in [false, true] {
                let small_below = GlassRecipe::for_surface(material, 24.0, dark);
                let small = GlassRecipe::for_surface(material, 64.0, dark);
                let mid = GlassRecipe::for_surface(material, 112.0, dark);
                let large = GlassRecipe::for_surface(material, 160.0, dark);
                let large_above = GlassRecipe::for_surface(material, 400.0, dark);

                assert_eq!(small_below, small, "below 64dp must clamp to small recipe");
                assert_eq!(large_above, large, "above 160dp must clamp to large recipe");
                assert!(
                    large.blur_center > small.blur_center,
                    "large panels should blur deeper than small controls"
                );
                let expected_mid = mix_recipes(&small, &large, 0.5);
                assert_eq!(mid, expected_mid, "112dp is exact midpoint of 64..=160dp");
            }
        }
    }

    #[test]
    fn mix_recipes_is_deterministic_and_clamps_t() {
        let a = GlassRecipe::for_surface(GlassMaterial::Regular, 64.0, true);
        let b = GlassRecipe::for_surface(GlassMaterial::Clear, 160.0, false);

        assert_eq!(mix_recipes(&a, &b, -0.5), a);
        assert_eq!(mix_recipes(&a, &b, 0.0), a);
        assert_eq!(mix_recipes(&a, &b, 1.0), b);
        assert_eq!(mix_recipes(&a, &b, 2.5), b);
        assert_eq!(mix_recipes(&a, &b, f32::NAN), a);

        let half = mix_recipes(&a, &b, 0.5);
        assert!((half.blur_center - (a.blur_center + b.blur_center) * 0.5).abs() < 1e-6);
        assert!(
            (half.refract_inner_strength
                - (a.refract_inner_strength + b.refract_inner_strength) * 0.5)
                .abs()
                < 1e-6
        );
    }

    #[test]
    fn tone_and_tint_matrices_behave_accurately_and_stay_finite() {
        let dark_regular = GlassRecipe::for_surface(GlassMaterial::Regular, 100.0, true);
        let light_regular = GlassRecipe::for_surface(GlassMaterial::Regular, 100.0, false);

        let dark_m = tone_matrix(&dark_regular);
        let light_m = tone_matrix(&light_regular);
        for m in [dark_m, light_m] {
            assert!(m.iter().flatten().all(|v| v.is_finite()));
        }

        let mid_gray = [0.5, 0.5, 0.5];
        let dark_out = apply_color_matrix(mid_gray, &dark_m);
        let light_out = apply_color_matrix(mid_gray, &light_m);
        assert!(
            light_out[0] > dark_out[0],
            "light tone matrix must lift mid-gray above dark tone matrix: {light_out:?} vs {dark_out:?}"
        );

        // Saturated input should remain saturated (> 1.0 saturation boost).
        let vivid_in = [0.7, 0.3, 0.3];
        let vivid_out = apply_color_matrix(vivid_in, &dark_m);
        assert!(
            (vivid_out[0] - vivid_out[1]) > (vivid_in[0] - vivid_in[1]) * dark_regular.tone_gain,
            "tone_matrix saturation > 1.0 must expand chroma spread"
        );

        // Untinted returns exact identity.
        assert_eq!(tint_matrix(None, true, 0.5), IDENTITY_COLOR_MATRIX);
        assert_eq!(
            tint_matrix(Some(Color::TRANSPARENT), false, 0.5),
            IDENTITY_COLOR_MATRIX
        );

        // Tinted pulls gray toward the tint hue.
        let blue_tint = tint_matrix(
            Some(Color {
                r: 0.0,
                g: 0.2,
                b: 0.9,
                a: 0.35,
            }),
            true,
            0.2,
        );
        let tinted = apply_color_matrix(mid_gray, &blue_tint);
        assert!(
            tinted[2] > tinted[0],
            "blue tint must shift blue above red: {tinted:?}"
        );
    }

    #[test]
    fn outset_and_reach_bounds_across_dpi_scales() {
        for scale in [1.0f32, 1.5, 2.0] {
            for material in [
                GlassMaterial::Regular,
                GlassMaterial::Clear,
                GlassMaterial::Lens,
            ] {
                let recipe = GlassRecipe::for_surface(material, 120.0, true);
                let out = outset(&recipe, scale);
                let r = reach(&recipe, scale);
                assert!(out.is_valid(), "invalid outset at {scale}x: {out:?}");
                assert!(
                    out.bottom >= out.top,
                    "downward shadow offset requires bottom >= top outset: {out:?}"
                );
                assert!(
                    out.left >= recipe.hairline_width,
                    "outset must cover outward hairline at {scale}x"
                );
                assert!(
                    r >= out.max_extent(),
                    "reach ({r}) must be at least max outset ({}) at {scale}x",
                    out.max_extent()
                );
                assert!(r.is_finite() && r <= 128.0);
            }
        }
    }

    #[test]
    fn recipe_cache_reuses_entries_for_same_key() {
        let mut cache = GlassRecipeCache::new();
        let a = cache.get_or_compute(GlassMaterial::Regular, 80.0, true, 2.0);
        let b = cache.get_or_compute(GlassMaterial::Regular, 80.0, true, 2.0);
        assert_eq!(a, b);
        assert_eq!(cache.len(), 1);
        let _c = cache.get_or_compute(GlassMaterial::Clear, 80.0, false, 1.5);
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn pyramid_mip_levels_bounded() {
        assert_eq!(pyramid_mip_levels(1, 1), 1);
        assert_eq!(pyramid_mip_levels(32, 32), 6);
        assert_eq!(pyramid_mip_levels(128, 64), MAX_PYRAMID_MIPS);
        assert_eq!(pyramid_mip_levels(2560, 1440), MAX_PYRAMID_MIPS);
    }
}
