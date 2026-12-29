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

/// Flat, linearly interpolable iOS 27 optical parameters for a glass surface.
///
/// All spatial fields are in logical dp unless otherwise noted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassRecipe {
    /// Interior/center blur radius (dp).
    pub blur_center: f32,
    /// Outer edge blur radius near `d = 0` (dp).
    pub blur_edge: f32,
    /// Depth from boundary over which blur transitions from edge to center (dp).
    pub blur_depth: f32,
    /// Inner refraction band width (dp).
    pub refract_inner_width: f32,
    /// Inner refraction peak displacement (dp).
    pub refract_inner_strength: f32,
    /// Outer edge refraction band width (dp).
    pub refract_outer_width: f32,
    /// Outer edge refraction peak displacement (dp).
    pub refract_outer_strength: f32,
    /// Center-leaning normal bias (`0..=1`) creating dome-like lens curvature.
    pub ovalization: f32,
    /// Edge color bleed mix factor (`0..=1`) pulling outside hue into the rim.
    pub bleed_amount: f32,
    /// Depth from edge over which color bleed decays (dp).
    pub bleed_width: f32,
    /// Distance outside boundary sampled for color bleed (dp).
    pub bleed_offset: f32,
    /// Additive sRGB tone lift.
    pub tone_lift: f32,
    /// Multiplicative sRGB contrast/gain slope.
    pub tone_gain: f32,
    /// sRGB saturation multiplier (`1.0` = neutral, `> 1.0` = vibrant).
    pub tone_saturation: f32,
    /// Edge bleed saturation multiplier.
    pub bleed_saturation: f32,
    /// Top directional specular lobe gain.
    pub rim_top_gain: f32,
    /// Bottom bounce specular lobe gain.
    pub rim_bottom_gain: f32,
    /// Saturation boost applied to vivid rim highlights.
    pub rim_saturation: f32,
    /// Inner rim stroke width (dp).
    pub rim_width: f32,
    /// Broad soft diffuse rim lobe intensity.
    pub rim_diffuse: f32,
    /// Outward hairline opacity just outside `d = 0`.
    pub hairline_opacity: f32,
    /// Outward hairline thickness (dp).
    pub hairline_width: f32,
    /// Integrated inner shadow ring opacity just inside `d = 0`.
    pub ring_opacity: f32,
    /// Integrated inner shadow ring width (dp).
    pub ring_width: f32,
    /// Soft outer drop shadow peak opacity.
    pub shadow_opacity: f32,
    /// Soft outer drop shadow blur radius (dp).
    pub shadow_blur: f32,
    /// Soft outer drop shadow vertical offset (dp).
    pub shadow_offset_y: f32,
    /// Uniform surface lift when interactive pointer glow is active.
    pub glow_lift: f32,
    /// Radial Gaussian spot intensity at pointer position.
    pub glow_spot: f32,
    /// Radial Gaussian spot radius (dp).
    pub glow_radius: f32,
    /// Apple continuous-curvature Squircle exponent (`~4.0..=5.0`).
    pub squircle_n: f32,
}

impl GlassRecipe {
    /// Packs the recipe into a flat deterministic `f32` vector for interpolation.
    pub const fn to_vec_array(self) -> [f32; GLASS_RECIPE_LEN] {
        [
            self.blur_center,
            self.blur_edge,
            self.blur_depth,
            self.refract_inner_width,
            self.refract_inner_strength,
            self.refract_outer_width,
            self.refract_outer_strength,
            self.ovalization,
            self.bleed_amount,
            self.bleed_width,
            self.bleed_offset,
            self.tone_lift,
            self.tone_gain,
            self.tone_saturation,
            self.bleed_saturation,
            self.rim_top_gain,
            self.rim_bottom_gain,
            self.rim_saturation,
            self.rim_width,
            self.rim_diffuse,
            self.hairline_opacity,
            self.hairline_width,
            self.ring_opacity,
            self.ring_width,
            self.shadow_opacity,
            self.shadow_blur,
            self.shadow_offset_y,
            self.glow_lift,
            self.glow_spot,
            self.glow_radius,
            self.squircle_n,
        ]
    }

    /// Reconstructs a [`GlassRecipe`] from its flat `f32` vector.
    pub const fn from_vec_array(v: [f32; GLASS_RECIPE_LEN]) -> Self {
        Self {
            blur_center: v[0],
            blur_edge: v[1],
            blur_depth: v[2],
            refract_inner_width: v[3],
            refract_inner_strength: v[4],
            refract_outer_width: v[5],
            refract_outer_strength: v[6],
            ovalization: v[7],
            bleed_amount: v[8],
            bleed_width: v[9],
            bleed_offset: v[10],
            tone_lift: v[11],
            tone_gain: v[12],
            tone_saturation: v[13],
            bleed_saturation: v[14],
            rim_top_gain: v[15],
            rim_bottom_gain: v[16],
            rim_saturation: v[17],
            rim_width: v[18],
            rim_diffuse: v[19],
            hairline_opacity: v[20],
            hairline_width: v[21],
            ring_opacity: v[22],
            ring_width: v[23],
            shadow_opacity: v[24],
            shadow_blur: v[25],
            shadow_offset_y: v[26],
            glow_lift: v[27],
            glow_spot: v[28],
            glow_radius: v[29],
            squircle_n: v[30],
        }
    }

    /// Returns true when every parameter in the recipe is finite.
    #[cfg(test)]
    pub fn is_finite(&self) -> bool {
        self.to_vec_array().iter().all(|v| v.is_finite())
    }

    /// Validates finiteness and non-negative spatial bounds.
    pub fn validate(self) -> Result<Self, DecorationError> {
        let fields = [
            ("glass.blur_center", self.blur_center, true),
            ("glass.blur_edge", self.blur_edge, true),
            ("glass.blur_depth", self.blur_depth, true),
            ("glass.refract_inner_width", self.refract_inner_width, true),
            (
                "glass.refract_inner_strength",
                self.refract_inner_strength,
                true,
            ),
            ("glass.refract_outer_width", self.refract_outer_width, true),
            (
                "glass.refract_outer_strength",
                self.refract_outer_strength,
                true,
            ),
            ("glass.ovalization", self.ovalization, true),
            ("glass.bleed_amount", self.bleed_amount, true),
            ("glass.bleed_width", self.bleed_width, true),
            ("glass.bleed_offset", self.bleed_offset, true),
            ("glass.tone_lift", self.tone_lift, false),
            ("glass.tone_gain", self.tone_gain, false),
            ("glass.tone_saturation", self.tone_saturation, true),
            ("glass.bleed_saturation", self.bleed_saturation, true),
            ("glass.rim_top_gain", self.rim_top_gain, true),
            ("glass.rim_bottom_gain", self.rim_bottom_gain, true),
            ("glass.rim_saturation", self.rim_saturation, true),
            ("glass.rim_width", self.rim_width, true),
            ("glass.rim_diffuse", self.rim_diffuse, true),
            ("glass.hairline_opacity", self.hairline_opacity, true),
            ("glass.hairline_width", self.hairline_width, true),
            ("glass.ring_opacity", self.ring_opacity, true),
            ("glass.ring_width", self.ring_width, true),
            ("glass.shadow_opacity", self.shadow_opacity, true),
            ("glass.shadow_blur", self.shadow_blur, true),
            ("glass.shadow_offset_y", self.shadow_offset_y, false),
            ("glass.glow_lift", self.glow_lift, true),
            ("glass.glow_spot", self.glow_spot, true),
            ("glass.glow_radius", self.glow_radius, true),
            ("glass.squircle_n", self.squircle_n, true),
        ];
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

const REGULAR_DARK_SMALL: GlassRecipe = GlassRecipe {
    blur_center: 7.0,
    blur_edge: 2.0,
    blur_depth: 10.0,
    refract_inner_width: 12.0,
    refract_inner_strength: 6.5,
    refract_outer_width: 4.5,
    refract_outer_strength: 3.5,
    ovalization: 0.35,
    bleed_amount: 0.22,
    bleed_width: 8.0,
    bleed_offset: 6.0,
    tone_lift: -0.04,
    tone_gain: 0.84,
    tone_saturation: 1.45,
    bleed_saturation: 1.55,
    rim_top_gain: 0.70,
    rim_bottom_gain: 0.34,
    rim_saturation: 1.35,
    rim_width: 1.1,
    rim_diffuse: 0.08,
    hairline_opacity: 0.24,
    hairline_width: 0.75,
    ring_opacity: 0.20,
    ring_width: 1.5,
    shadow_opacity: 0.14,
    shadow_blur: 6.0,
    shadow_offset_y: 2.0,
    glow_lift: 0.14,
    glow_spot: 0.36,
    glow_radius: 44.0,
    squircle_n: 4.4,
};

const REGULAR_DARK_LARGE: GlassRecipe = GlassRecipe {
    blur_center: 14.0,
    blur_edge: 4.0,
    blur_depth: 18.0,
    refract_inner_width: 20.0,
    refract_inner_strength: 10.0,
    refract_outer_width: 7.0,
    refract_outer_strength: 5.0,
    ovalization: 0.20,
    bleed_amount: 0.34,
    bleed_width: 14.0,
    bleed_offset: 10.0,
    tone_lift: -0.06,
    tone_gain: 0.78,
    tone_saturation: 1.50,
    bleed_saturation: 1.65,
    rim_top_gain: 0.64,
    rim_bottom_gain: 0.30,
    rim_saturation: 1.30,
    rim_width: 1.25,
    rim_diffuse: 0.07,
    hairline_opacity: 0.22,
    hairline_width: 0.75,
    ring_opacity: 0.22,
    ring_width: 1.75,
    shadow_opacity: 0.16,
    shadow_blur: 9.0,
    shadow_offset_y: 3.0,
    glow_lift: 0.10,
    glow_spot: 0.28,
    glow_radius: 68.0,
    squircle_n: 4.4,
};

const REGULAR_LIGHT_SMALL: GlassRecipe = GlassRecipe {
    blur_center: 7.5,
    blur_edge: 2.2,
    blur_depth: 10.0,
    refract_inner_width: 12.0,
    refract_inner_strength: 6.5,
    refract_outer_width: 4.5,
    refract_outer_strength: 3.5,
    ovalization: 0.35,
    bleed_amount: 0.20,
    bleed_width: 8.0,
    bleed_offset: 6.0,
    tone_lift: 0.18,
    tone_gain: 0.80,
    tone_saturation: 1.40,
    bleed_saturation: 1.50,
    rim_top_gain: 0.82,
    rim_bottom_gain: 0.40,
    rim_saturation: 1.25,
    rim_width: 1.1,
    rim_diffuse: 0.10,
    hairline_opacity: 0.28,
    hairline_width: 0.75,
    ring_opacity: 0.12,
    ring_width: 1.25,
    shadow_opacity: 0.08,
    shadow_blur: 6.0,
    shadow_offset_y: 2.0,
    glow_lift: 0.16,
    glow_spot: 0.34,
    glow_radius: 44.0,
    squircle_n: 4.4,
};

const REGULAR_LIGHT_LARGE: GlassRecipe = GlassRecipe {
    blur_center: 14.5,
    blur_edge: 4.0,
    blur_depth: 18.0,
    refract_inner_width: 20.0,
    refract_inner_strength: 10.0,
    refract_outer_width: 7.0,
    refract_outer_strength: 5.0,
    ovalization: 0.20,
    bleed_amount: 0.32,
    bleed_width: 14.0,
    bleed_offset: 10.0,
    tone_lift: 0.22,
    tone_gain: 0.76,
    tone_saturation: 1.45,
    bleed_saturation: 1.60,
    rim_top_gain: 0.76,
    rim_bottom_gain: 0.36,
    rim_saturation: 1.20,
    rim_width: 1.25,
    rim_diffuse: 0.09,
    hairline_opacity: 0.26,
    hairline_width: 0.75,
    ring_opacity: 0.14,
    ring_width: 1.5,
    shadow_opacity: 0.10,
    shadow_blur: 9.0,
    shadow_offset_y: 3.0,
    glow_lift: 0.12,
    glow_spot: 0.26,
    glow_radius: 68.0,
    squircle_n: 4.4,
};

const CLEAR_DARK_SMALL: GlassRecipe = GlassRecipe {
    blur_center: 3.0,
    blur_edge: 0.8,
    blur_depth: 7.0,
    refract_inner_width: 11.0,
    refract_inner_strength: 7.5,
    refract_outer_width: 4.0,
    refract_outer_strength: 4.0,
    ovalization: 0.40,
    bleed_amount: 0.16,
    bleed_width: 6.0,
    bleed_offset: 5.0,
    tone_lift: -0.02,
    tone_gain: 0.94,
    tone_saturation: 1.25,
    bleed_saturation: 1.40,
    rim_top_gain: 0.74,
    rim_bottom_gain: 0.36,
    rim_saturation: 1.45,
    rim_width: 1.05,
    rim_diffuse: 0.07,
    hairline_opacity: 0.24,
    hairline_width: 0.75,
    ring_opacity: 0.16,
    ring_width: 1.25,
    shadow_opacity: 0.10,
    shadow_blur: 5.0,
    shadow_offset_y: 1.5,
    glow_lift: 0.16,
    glow_spot: 0.40,
    glow_radius: 40.0,
    squircle_n: 4.4,
};

const CLEAR_DARK_LARGE: GlassRecipe = GlassRecipe {
    blur_center: 5.5,
    blur_edge: 1.5,
    blur_depth: 12.0,
    refract_inner_width: 18.0,
    refract_inner_strength: 11.0,
    refract_outer_width: 6.0,
    refract_outer_strength: 5.5,
    ovalization: 0.25,
    bleed_amount: 0.24,
    bleed_width: 10.0,
    bleed_offset: 8.0,
    tone_lift: -0.03,
    tone_gain: 0.92,
    tone_saturation: 1.30,
    bleed_saturation: 1.45,
    rim_top_gain: 0.68,
    rim_bottom_gain: 0.32,
    rim_saturation: 1.40,
    rim_width: 1.15,
    rim_diffuse: 0.06,
    hairline_opacity: 0.22,
    hairline_width: 0.75,
    ring_opacity: 0.18,
    ring_width: 1.5,
    shadow_opacity: 0.12,
    shadow_blur: 8.0,
    shadow_offset_y: 2.5,
    glow_lift: 0.12,
    glow_spot: 0.32,
    glow_radius: 64.0,
    squircle_n: 4.4,
};

const CLEAR_LIGHT_SMALL: GlassRecipe = GlassRecipe {
    blur_center: 3.0,
    blur_edge: 0.8,
    blur_depth: 7.0,
    refract_inner_width: 11.0,
    refract_inner_strength: 7.5,
    refract_outer_width: 4.0,
    refract_outer_strength: 4.0,
    ovalization: 0.40,
    bleed_amount: 0.14,
    bleed_width: 6.0,
    bleed_offset: 5.0,
    tone_lift: 0.08,
    tone_gain: 0.94,
    tone_saturation: 1.25,
    bleed_saturation: 1.40,
    rim_top_gain: 0.84,
    rim_bottom_gain: 0.40,
    rim_saturation: 1.35,
    rim_width: 1.05,
    rim_diffuse: 0.09,
    hairline_opacity: 0.28,
    hairline_width: 0.75,
    ring_opacity: 0.10,
    ring_width: 1.25,
    shadow_opacity: 0.06,
    shadow_blur: 5.0,
    shadow_offset_y: 1.5,
    glow_lift: 0.16,
    glow_spot: 0.38,
    glow_radius: 40.0,
    squircle_n: 4.4,
};

const CLEAR_LIGHT_LARGE: GlassRecipe = GlassRecipe {
    blur_center: 5.5,
    blur_edge: 1.5,
    blur_depth: 12.0,
    refract_inner_width: 18.0,
    refract_inner_strength: 11.0,
    refract_outer_width: 6.0,
    refract_outer_strength: 5.5,
    ovalization: 0.25,
    bleed_amount: 0.22,
    bleed_width: 10.0,
    bleed_offset: 8.0,
    tone_lift: 0.10,
    tone_gain: 0.92,
    tone_saturation: 1.30,
    bleed_saturation: 1.45,
    rim_top_gain: 0.78,
    rim_bottom_gain: 0.36,
    rim_saturation: 1.30,
    rim_width: 1.15,
    rim_diffuse: 0.08,
    hairline_opacity: 0.26,
    hairline_width: 0.75,
    ring_opacity: 0.12,
    ring_width: 1.5,
    shadow_opacity: 0.08,
    shadow_blur: 8.0,
    shadow_offset_y: 2.5,
    glow_lift: 0.12,
    glow_spot: 0.30,
    glow_radius: 64.0,
    squircle_n: 4.4,
};

const LENS_DARK: GlassRecipe = GlassRecipe {
    blur_center: 1.2,
    blur_edge: 0.4,
    blur_depth: 5.0,
    refract_inner_width: 14.0,
    refract_inner_strength: 10.5,
    refract_outer_width: 5.0,
    refract_outer_strength: 5.5,
    ovalization: 0.58,
    bleed_amount: 0.12,
    bleed_width: 5.0,
    bleed_offset: 4.0,
    tone_lift: 0.02,
    tone_gain: 1.02,
    tone_saturation: 1.32,
    bleed_saturation: 1.45,
    rim_top_gain: 0.76,
    rim_bottom_gain: 0.38,
    rim_saturation: 1.50,
    rim_width: 1.1,
    rim_diffuse: 0.10,
    hairline_opacity: 0.28,
    hairline_width: 0.75,
    ring_opacity: 0.14,
    ring_width: 1.2,
    shadow_opacity: 0.16,
    shadow_blur: 7.0,
    shadow_offset_y: 2.5,
    glow_lift: 0.18,
    glow_spot: 0.44,
    glow_radius: 36.0,
    squircle_n: 4.6,
};

const LENS_LIGHT: GlassRecipe = GlassRecipe {
    tone_lift: 0.10,
    tone_gain: 0.98,
    rim_top_gain: 0.86,
    rim_bottom_gain: 0.42,
    hairline_opacity: 0.32,
    ring_opacity: 0.10,
    shadow_opacity: 0.09,
    ..LENS_DARK
};

const KNOB_DARK: GlassRecipe = GlassRecipe {
    blur_center: 2.0,
    blur_edge: 0.6,
    blur_depth: 6.0,
    refract_inner_width: 10.0,
    refract_inner_strength: 8.5,
    refract_outer_width: 4.0,
    refract_outer_strength: 4.5,
    ovalization: 0.65,
    bleed_amount: 0.14,
    bleed_width: 5.0,
    bleed_offset: 4.0,
    tone_lift: 0.04,
    tone_gain: 0.96,
    tone_saturation: 1.35,
    bleed_saturation: 1.45,
    rim_top_gain: 0.78,
    rim_bottom_gain: 0.36,
    rim_saturation: 1.45,
    rim_width: 1.05,
    rim_diffuse: 0.09,
    hairline_opacity: 0.28,
    hairline_width: 0.75,
    ring_opacity: 0.16,
    ring_width: 1.1,
    shadow_opacity: 0.14,
    shadow_blur: 6.0,
    shadow_offset_y: 2.0,
    glow_lift: 0.16,
    glow_spot: 0.42,
    glow_radius: 30.0,
    squircle_n: 2.0,
};

const KNOB_LIGHT: GlassRecipe = GlassRecipe {
    tone_lift: 0.14,
    tone_gain: 0.92,
    rim_top_gain: 0.88,
    rim_bottom_gain: 0.40,
    hairline_opacity: 0.34,
    ring_opacity: 0.10,
    shadow_opacity: 0.08,
    ..KNOB_DARK
};

const THUMB_DARK: GlassRecipe = GlassRecipe {
    blur_center: 1.8,
    blur_edge: 0.5,
    blur_depth: 5.5,
    refract_inner_width: 9.0,
    refract_inner_strength: 7.5,
    refract_outer_width: 3.5,
    refract_outer_strength: 4.0,
    ovalization: 0.60,
    bleed_amount: 0.12,
    bleed_width: 4.5,
    bleed_offset: 4.0,
    tone_lift: 0.05,
    tone_gain: 0.96,
    tone_saturation: 1.30,
    bleed_saturation: 1.40,
    rim_top_gain: 0.74,
    rim_bottom_gain: 0.34,
    rim_saturation: 1.40,
    rim_width: 1.0,
    rim_diffuse: 0.08,
    hairline_opacity: 0.26,
    hairline_width: 0.75,
    ring_opacity: 0.15,
    ring_width: 1.0,
    shadow_opacity: 0.12,
    shadow_blur: 5.0,
    shadow_offset_y: 1.5,
    glow_lift: 0.16,
    glow_spot: 0.40,
    glow_radius: 28.0,
    squircle_n: 2.0,
};

const THUMB_LIGHT: GlassRecipe = GlassRecipe {
    tone_lift: 0.16,
    tone_gain: 0.90,
    rim_top_gain: 0.84,
    rim_bottom_gain: 0.38,
    hairline_opacity: 0.32,
    ring_opacity: 0.09,
    shadow_opacity: 0.07,
    ..THUMB_DARK
};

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
pub fn tone_matrix(recipe: &GlassRecipe, _dark: bool) -> ColorMatrix3x4 {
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
        out.top += extra;
        out.right += extra;
        out.bottom += extra;
        out.left += extra;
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
        *self.entries.entry(key).or_insert_with(|| {
            let recipe = GlassRecipe::for_surface(material, shortest_side_dp, dark);
            CachedGlassOptics {
                recipe,
                tone: tone_matrix(&recipe, dark),
                bleed: bleed_matrix(&recipe, dark),
                outset: outset(&recipe, scale),
                reach: reach(&recipe, scale),
            }
        })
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

        let dark_m = tone_matrix(&dark_regular, true);
        let light_m = tone_matrix(&light_regular, false);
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
